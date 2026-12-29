use smithay::reexports::wayland_server::Display;
use tehuti::{notice::notice_buffer, state::Compositor};
use tehuti_protocol::{Event, Text, parse_context};

const BACKGROUND: [u8; 4] = [32, 32, 32, 255];

fn notice_pixels(text: &str) -> Vec<u8> {
    let mut buffer = notice_buffer(text);
    let mut result = Vec::new();
    let Ok(()) = buffer.render().draw::<_, core::convert::Infallible>(|pixels| {
        result = pixels.to_vec();
        Ok(Vec::new())
    });
    result
}

fn spoken_notice(compositor: &mut Compositor, text: &str) -> Result<Vec<u8>, Box<dyn core::error::Error>> {
    let context = format!("app_id = '*'\n[buttons]\n[speech]\nreport = {{ notify = {text:?} }}");
    compositor.set_contexts(vec![parse_context(&context)?]);
    compositor.handle(&Event::Speech {
        text: Text::new("report".into())?,
    });
    let visible = compositor.visible_notice_text().ok_or("missing notice")?;
    assert_eq!(visible, text, "the speech action raises the requested notice");
    Ok(notice_pixels(&visible))
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn notices_draw_letters_and_punctuation() -> Result<(), Box<dyn core::error::Error>> {
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    for character in ["Å", "æ", "ø", "+", ",", "(", ")", "'", "!", "="] {
        let pixels = spoken_notice(&mut compositor, character)?;
        assert!(
            pixels.as_chunks::<4>().0.iter().any(|pixel| *pixel != BACKGROUND),
            "{character}"
        );
    }
    assert_ne!(
        spoken_notice(&mut compositor, "æ")?,
        spoken_notice(&mut compositor, "ø")?
    );
    assert_ne!(
        spoken_notice(&mut compositor, "A")?,
        spoken_notice(&mut compositor, "a")?
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn notices_fit_their_longest_line() -> Result<(), Box<dyn core::error::Error>> {
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    let wide = spoken_notice(&mut compositor, &"W".repeat(40))?;
    let narrow = spoken_notice(&mut compositor, &"i".repeat(40))?;
    assert!(wide.len() > narrow.len(), "wide letters get more space");
    let pixels = wide.as_chunks::<4>().0;
    let width = pixels.len() / 32;
    assert!(
        pixels
            .chunks_exact(width)
            .all(|row| row.last() == Some(&BACKGROUND))
    );
    let ink = |bytes: &[u8]| {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel != BACKGROUND)
            .count()
    };
    assert_eq!(ink(&wide), 40 * ink(&notice_pixels("W")), "all forty letters fit");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{BACKGROUND, notice_pixels};

    fn notice_bytes(text: &str) -> usize {
        notice_pixels(text).len()
    }

    proptest::proptest! {
        #[test]
        fn wrapping_keeps_two_words_whole(
            first in "[A-Z]{20,39}", second in "[A-Z]{20,40}"
        ) {
            proptest::prop_assert_eq!(
                notice_pixels(&format!("{first} {second}")),
                notice_pixels(&format!("{first}\n{second}")),
            );
        }
    }

    #[test]
    fn notice_draws_every_ascii_letter_in_both_cases() {
        for letter in b'A'..=b'Z' {
            let uppercase = notice_pixels(&char::from(letter).to_string());
            let lowercase = notice_pixels(&char::from(letter).to_ascii_lowercase().to_string());
            for pixels in [&uppercase, &lowercase] {
                assert!(
                    pixels.as_chunks::<4>().0.iter().any(|pixel| *pixel != BACKGROUND),
                    "{letter}"
                );
            }
            assert_ne!(uppercase, lowercase, "{letter}");
        }
    }

    #[test]
    fn notice_wraps_a_word_longer_than_forty_columns_after_a_short_word() {
        assert_eq!(
            notice_pixels(&format!("ON {}", "N".repeat(41))),
            notice_pixels(&format!("ON\n{}\nN", "N".repeat(40))),
        );
    }

    #[test]
    fn notice_keeps_a_forty_column_word_on_one_line() {
        assert_eq!(
            notice_pixels(&format!("{} ON", "N".repeat(40))),
            notice_pixels(&format!("{}\nON", "N".repeat(40))),
        );
    }

    #[test]
    fn a_menu_label_stays_in_place_when_its_row_is_selected() {
        let last_ink_column = |text: &str| {
            let pixels = notice_pixels(text);
            let width = pixels.len() / 4 / 32;
            let cells = pixels.as_chunks::<4>().0;
            cells
                .iter()
                .enumerate()
                .filter(|(_, pixel)| **pixel != BACKGROUND)
                .map(|(index, _)| index % width)
                .max()
        };
        assert_eq!(last_ink_column("> SETTINGS"), last_ink_column("  SETTINGS"));
    }

    #[test]
    fn capitals_stand_fourteen_pixels_tall() {
        let pixels = notice_pixels("H");
        let ink_rows = pixels
            .as_chunks::<4>()
            .0
            .as_chunks::<64>()
            .0
            .iter()
            .filter(|row| row.iter().any(|pixel| *pixel != BACKGROUND))
            .count();
        assert_eq!(ink_rows, 14);
    }

    #[test]
    fn notice_wraps_at_the_last_space_before_forty_columns() {
        assert_eq!(
            notice_pixels("TEXT MUST WRAP AT A WORD BOUNDARY NEAR THE EDGE"),
            notice_pixels("TEXT MUST WRAP AT A WORD BOUNDARY NEAR\nTHE EDGE"),
        );
    }

    #[test]
    fn the_dot_follows_the_last_word_of_a_wrapped_label() {
        let label = format!("{} done", "W".repeat(40));
        let mut marked = tehuti::notice::marked_notice_buffer(&label, Some(0));
        let Ok(()) = marked.render().draw::<_, core::convert::Infallible>(|pixels| {
            let (first, second) = pixels.split_at(pixels.len() / 2);
            let dot = [56, 184, 255, 255];
            assert!(!first.as_chunks::<4>().0.contains(&dot));
            assert!(second.as_chunks::<4>().0.contains(&dot));
            Ok(Vec::new())
        });
    }

    #[test]
    fn mouse_emoji_has_artwork_and_a_transparent_background() {
        let pixels = notice_pixels("🖱");
        assert_eq!(pixels.len(), 48 * 48 * 4);
        assert_eq!(&pixels[..4], &[0; 4]);
        assert!(pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 200));
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| pixel[3] == 0)
                .count()
                > 1000
        );
    }

    #[test]
    fn short_notice_fits_its_text() {
        assert!(notice_bytes("MOUSE MODE") > notice_bytes("MOUSE"));
    }

    #[test]
    fn multiline_notice_fits_its_longest_visible_line() {
        assert_eq!(
            notice_bytes("ON\nMOUSE MODE\nOFF"),
            3 * notice_bytes("MOUSE MODE")
        );
    }

    #[test]
    fn empty_notice_keeps_a_minimum_size() {
        assert_eq!(notice_bytes(""), 64 * 32 * 4);
    }

    #[test]
    fn long_notice_keeps_the_last_letter_on_a_second_line() {
        let text = format!("{}Z", "N".repeat(40));
        let pixels = notice_pixels(&text);
        assert_eq!(pixels.len(), 2 * notice_bytes(&"N".repeat(40)));
        assert!(
            pixels[pixels.len() / 2..]
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| *pixel != BACKGROUND)
        );
    }

    #[test]
    fn notice_size_is_bounded_by_visible_text() {
        let text = format!("{}\n{}", "N".repeat(50), "ON\n".repeat(12));
        assert_eq!(notice_bytes(&text), 10 * notice_bytes(&"N".repeat(40)));
    }
}
