#[cfg(test)]
mod tests {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        input::{SyntheticPad, route},
        state::Compositor,
        text_faults::{Surface, faults_of},
    };
    use tehuti_core::{
        choice::{Choice, Entry, Open, Outcome, Slot},
        pad::PadFamily,
    };
    use tehuti_protocol::{ButtonName, ButtonState, Event};

    const SIZE: (i32, i32) = (1920, 1080);
    const LIVE: [u8; 4] = [119, 88, 36, 255];

    fn yes_no() -> Choice {
        Choice::yes_no(
            "Close Example?",
            Entry::new("Close").with_symbol("close"),
            Entry::new("Keep open"),
        )
    }

    fn eight() -> Choice {
        Choice::new(
            "Guide",
            ["Mute", "Mic", "Next speaker", "Keyboard", "Mouse", "Settings"]
                .into_iter()
                .map(Entry::new)
                .collect(),
        )
    }

    fn apps() -> Choice {
        Choice::new(
            "Open an application",
            (1..=40)
                .map(|index| {
                    Entry::new(format!("Application {index}")).with_state(format!("{index} min ago"))
                })
                .collect(),
        )
        .named()
    }

    fn colours(pixels: &[u8]) -> std::collections::HashSet<[u8; 4]> {
        pixels.as_chunks::<4>().0.iter().copied().collect()
    }

    fn count(pixels: &[u8], wanted: [u8; 4]) -> usize {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel == wanted)
            .count()
    }

    #[test]
    fn diamond_buttons_have_clear_corners_and_smooth_circular_edges()
    -> Result<(), Box<dyn core::error::Error>> {
        let pixels = tehuti::choice::raster(&Open::new(yes_no()), PadFamily::Letters, SIZE)
            .ok_or("missing artwork")?;
        let alpha = |x: usize, y: usize| pixels[(y * 1920 + x) * 4 + 3];
        assert_eq!(alpha(720, 707), 0, "the West button's corner stays clear");
        assert!(
            (707..782).any(|y| (720..795).any(|x| matches!(alpha(x, y), 1..=239))),
            "the circular edge has fractional coverage"
        );
        Ok(())
    }

    #[test]
    fn every_layout_draws_inside_a_transparent_frame() -> Result<(), Box<dyn core::error::Error>> {
        for choice in [yes_no(), eight(), apps()] {
            let pixels = tehuti::choice::raster(&Open::new(choice), PadFamily::Letters, SIZE)
                .ok_or("missing artwork")?;
            assert_eq!(
                pixels.get(0..4),
                Some([0, 0, 0, 0].as_slice()),
                "the corner stays clear"
            );
            assert!(colours(&pixels).len() > 40, "text renders with smooth coverage");
        }
        Ok(())
    }

    #[test]
    fn each_filled_slot_adds_a_bright_label() -> Result<(), Box<dyn core::error::Error>> {
        let cards = |entries: usize| -> Result<usize, Box<dyn core::error::Error>> {
            let choice = Choice::new(
                "Pick",
                (0..entries).map(|index| Entry::new(index.to_string())).collect(),
            );
            let pixels = tehuti::choice::raster(&Open::new(choice), PadFamily::Letters, SIZE)
                .ok_or("missing artwork")?;
            Ok(pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| pixel.iter().take(3).all(|channel| *channel >= 200))
                .count())
        };
        let one = cards(1)?;
        let two = cards(2)?;
        let four = cards(4)?;
        assert!(one > 0, "a filled slot has a card");
        assert!(
            two > one && four > two,
            "each filled slot adds card area: {one} {two} {four}"
        );
        Ok(())
    }

    #[test]
    fn the_list_highlights_the_selected_row_and_redraws_when_it_moves()
    -> Result<(), Box<dyn core::error::Error>> {
        let mut open = Open::new(apps());
        let first = tehuti::choice::raster(&open, PadFamily::Letters, SIZE).ok_or("missing artwork")?;
        assert!(count(&first, LIVE) > 1000, "the selected row uses the Live tone");
        open.press(ButtonName::DpadDown, PadFamily::Letters);
        let moved = tehuti::choice::raster(&open, PadFamily::Letters, SIZE).ok_or("missing artwork")?;
        assert!(first != moved, "moving the selection redraws");
        Ok(())
    }

    #[test]
    fn list_entries_draw_their_symbols() -> Result<(), Box<dyn core::error::Error>> {
        let plain = Open::new(Choice::new("Speaker", vec![Entry::new("Speakers")]).named());
        let symbol =
            Open::new(Choice::new("Speaker", vec![Entry::new("Speakers").with_symbol("\u{1f50a}")]).named());
        let plain = tehuti::choice::raster(&plain, PadFamily::Letters, SIZE).ok_or("missing artwork")?;
        let symbol = tehuti::choice::raster(&symbol, PadFamily::Letters, SIZE).ok_or("missing artwork")?;
        assert!(plain != symbol, "the output symbol must appear beside its label");
        Ok(())
    }

    #[test]
    fn an_answered_choice_draws_nothing() {
        let mut open = Open::new(yes_no());
        open.press(ButtonName::South, PadFamily::Letters);
        assert!(
            tehuti::choice::raster(&open, PadFamily::Letters, SIZE).is_none(),
            "the overlay closes once answered"
        );
    }

    #[test]
    fn the_synthetic_pad_answers_a_choice_through_the_compositor() -> Result<(), Box<dyn core::error::Error>>
    {
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.open_choice(yes_no());
        let mut pad = SyntheticPad::default();
        tap(&mut compositor, &mut pad, ButtonName::East)?;
        assert_eq!(
            compositor.choice().map(Open::outcome),
            Some(Outcome::Picked(1)),
            "B answers no"
        );
        Ok(())
    }

    /// Captures each layout through the headless output; set `TEHUTI_SHOT_COPY` to keep the PNGs.
    #[test]
    fn headless_screenshots_show_each_layout() -> Result<(), Box<dyn core::error::Error>> {
        let placed = Choice::placed(
            "Guide",
            vec![
                (Slot::West, Entry::new("Mute").with_state("on")),
                (Slot::North, Entry::new("Microphone").with_state("live")),
                (Slot::East, Entry::new("Next speaker").with_state("Headphones")),
            ],
        );
        for (name, choice) in [
            ("diamond-yes-no", yes_no()),
            ("diamond-placed", placed),
            ("double-diamond", eight()),
            ("list", apps()),
        ] {
            let root = tempfile::tempdir()?;
            let display = Display::<Compositor>::new()?;
            let mut compositor = Compositor::new(&display.handle())?;
            tehuti::driver::headless_output(&display.handle(), &mut compositor)?;
            let mut driver = tehuti::driver::Driver::bind(root.path(), tehuti::backend::Backend::Nested)?;
            let before = root.path().join("before.png");
            let _before = driver.execute(
                &mut compositor,
                tehuti::driver::Request::Shot { path: before.clone() },
            )?;
            compositor.open_choice(choice);
            let path = root.path().join("shot.png");
            let _shot = driver.execute(
                &mut compositor,
                tehuti::driver::Request::Shot { path: path.clone() },
            )?;
            let without = image::open(&before)?.to_rgba8();
            let with = image::open(&path)?.to_rgba8();
            let changed = without
                .pixels()
                .zip(with.pixels())
                .filter(|(left, right)| left != right)
                .count();
            assert!(changed > 20_000, "{name} changed only {changed} pixels");
            if let Ok(copy) = std::env::var("TEHUTI_SHOT_COPY") {
                let _bytes = std::fs::copy(&path, format!("{copy}-{name}.png"))?;
            }
        }
        Ok(())
    }

    #[test]
    fn headless_guide_press_draws_the_current_chords() -> Result<(), Box<dyn core::error::Error>> {
        let root = tempfile::tempdir()?;
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        tehuti::driver::headless_output(&display.handle(), &mut compositor)?;
        let mut driver = tehuti::driver::Driver::bind(root.path(), tehuti::backend::Backend::Nested)?;
        let before = root.path().join("before.png");
        let _before = driver.execute(
            &mut compositor,
            tehuti::driver::Request::Shot { path: before.clone() },
        )?;
        let mut pad = SyntheticPad::default();
        pad.push(Event::Button {
            name: ButtonName::Guide,
            state: ButtonState::Pressed,
        });
        route(&mut compositor, &mut pad)?;
        assert_eq!(
            compositor.guide_preview(),
            Some(tehuti_core::guide_preview::ChordSet::guide(false, false))
        );
        let path = root.path().join("guide.png");
        let _shot = driver.execute(
            &mut compositor,
            tehuti::driver::Request::Shot { path: path.clone() },
        )?;
        let without = image::open(before)?.to_rgba8();
        let with = image::open(&path)?.to_rgba8();
        assert!(
            with.pixels().any(|pixel| pixel.0 == [80, 200, 220, 255]),
            "the held preview draws the mic vector"
        );
        assert!(
            with.pixels().any(|pixel| pixel.0 == [245, 190, 110, 255]),
            "the held preview draws the speaker vector"
        );
        assert_ne!(without, with, "Guide artwork appears on press");
        if let Some(copy) = std::env::var_os("SHOT_DIR") {
            let _bytes = std::fs::copy(
                &path,
                std::path::PathBuf::from(copy).join("issue-960-guide-held.png"),
            )?;
        }
        Ok(())
    }

    #[test]
    fn guide_artwork_has_four_segments_action_icons_and_only_rim_badges()
    -> Result<(), Box<dyn core::error::Error>> {
        use tehuti_core::guide_preview::ChordSet;
        let live = tehuti::choice::guide_raster(ChordSet::guide(false, false), PadFamily::Letters, SIZE)
            .ok_or("missing Guide artwork")?;
        let muted = tehuti::choice::guide_raster(ChordSet::guide(true, true), PadFamily::Letters, SIZE)
            .ok_or("missing muted artwork")?;
        let pixel = |x: usize, y: usize| &live[(y * 1920 + x) * 4..(y * 1920 + x) * 4 + 4];
        assert_eq!(pixel(960, 490), [0, 0, 0, 0], "no title above the cross");
        assert_ne!(pixel(960, 740)[3], 0, "segments meet at the centre");
        assert_ne!(pixel(960, 870), [28, 24, 22, 255], "A holds the capture segment");
        assert!(count(&live, [220, 200, 80, 255]) > 100, "colourful mic icon");
        assert!(count(&live, [110, 190, 245, 255]) > 100, "colourful speaker icon");
        assert_ne!(live, muted, "mute state changes the icons visually");
        let mut renamed = ChordSet::guide(false, false);
        for slot in renamed.slots.iter_mut().flatten() {
            slot.label = "This label must never be drawn";
        }
        assert_eq!(
            live,
            tehuti::choice::guide_raster(renamed, PadFamily::Letters, SIZE).ok_or("missing artwork")?
        );
        Ok(())
    }

    const PLATE: core::ops::Range<usize> = 532..594;

    fn question_band(question: &str) -> Vec<[u8; 4]> {
        let choice = Choice::yes_no(question, Entry::new("Wait"), Entry::new("Force quit"));
        let pixels =
            tehuti::choice::raster(&Open::new(choice), PadFamily::Letters, SIZE).expect("choice artwork");
        pixels.as_chunks::<4>().0[PLATE.start * 1920..PLATE.end * 1920].to_vec()
    }

    #[test]
    fn a_question_has_a_plate_behind_its_whole_text() {
        for question in [
            "Close?",
            "Busy · Force quit closes all windows of this program",
            "A long window title that a browser took from a page · Force quit closes all windows of this program",
        ] {
            let band = question_band(question);
            let text: Vec<_> = band.iter().filter(|pixel| pixel[1] > 150).collect();
            assert!(text.len() > 100, "{question:?} is drawn");
            assert!(
                text.iter().all(|pixel| pixel[3] >= 240),
                "{question:?} on a plate"
            );
            assert_eq!(faults_of(Surface::Choice), [], "{question:?}");
        }
    }

    #[test]
    fn a_question_with_room_keeps_its_last_letter_at_every_size() {
        for size in [(1280, 720), (1366, 768), (1920, 1080), (2560, 1440), (3840, 2160)] {
            let picture = |question: &str| {
                let choice = Choice::yes_no(question, Entry::new("Wait"), Entry::new("Force quit"));
                tehuti::choice::raster(&Open::new(choice), PadFamily::Letters, size).expect("choice artwork")
            };
            assert!(
                picture("Busy · Force quit closes all windows of this app")
                    != picture("Busy · Force quit closes all windows of this apb"),
                "the end of the question is drawn at {size:?}"
            );
        }
    }

    #[test]
    fn a_question_too_long_for_its_plate_is_shortened() {
        let long = "Every window of this program ".repeat(9);
        let band = question_band(&long);
        assert_eq!(faults_of(Surface::Choice), [], "nothing is cut");
        assert!(
            band == question_band(&format!("{long}and more")),
            "the end is an ellipsis"
        );
        assert!(
            band.chunks(1920)
                .all(|row| row[..30].iter().chain(&row[1890..]).all(|pixel| pixel[3] == 0)),
            "the plate keeps a margin to the screen"
        );
        let ink: Vec<_> = band
            .iter()
            .enumerate()
            .filter(|(_, pixel)| pixel[1] > 150)
            .map(|(index, _)| (index % 1920, index / 1920))
            .collect();
        let end = ink.iter().map(|(column, _)| *column).max().expect("ink");
        assert!((1700..1856).contains(&end), "the text fills the plate: {end}");
        let dots: Vec<_> = ink
            .iter()
            .filter(|(column, _)| column + 24 > end)
            .map(|(_, row)| *row)
            .collect();
        let (highest, lowest) = (dots.iter().min().expect("dots"), dots.iter().max().expect("dots"));
        assert!(lowest - highest < 8, "only dots at the end: {highest}..{lowest}");
    }

    fn tap(compositor: &mut Compositor, pad: &mut SyntheticPad, name: ButtonName) -> std::io::Result<()> {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button { name, state });
        }
        route(compositor, pad)
    }
}
