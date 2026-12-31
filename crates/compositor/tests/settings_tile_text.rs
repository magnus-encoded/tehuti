#![expect(
    clippy::tests_outside_test_module,
    reason = "acceptance checks use exact top-level names"
)]

use proptest::prelude::*;
use tehuti::text_faults::{Surface, faults_of};
use tehuti_core::{
    dispatch::{ControllerInfo, Origin, Page, Settings},
    tiles::Focus,
};

type TestResult<T = ()> = Result<T, Box<dyn core::error::Error>>;

const BORDER: [u8; 4] = [90, 70, 40, 255];
const LEFT: usize = 80;
const TOP: usize = 222;
const GAP: usize = 14;
const SIDE: usize = 100;
const OUTPUTS: [(usize, usize); 4] = [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)];

fn pad(label: &str, origin: Origin) -> ControllerInfo {
    ControllerInfo {
        controls: None,
        origin,
        name: label.to_owned(),
        key: format!("{label} {origin:?}"),
        label: label.to_owned(),
    }
}

fn input_page(labels: &[&str], origin: Origin) -> Settings {
    let mut settings = Settings::default();
    settings.open = true;
    settings.page = Page::Input;
    settings.input.controllers = labels.iter().map(|label| pad(label, origin)).collect();
    settings.input.focus = Focus { row: 0, col: 0 };
    settings
}

struct Picture {
    pixels: Vec<[u8; 4]>,
    size: (usize, usize),
}

impl Picture {
    fn draw(settings: &Settings, size: (usize, usize)) -> TestResult<Self> {
        let output = (i32::try_from(size.0)?, i32::try_from(size.1)?);
        let mut buffer =
            tehuti::settings::buffer(settings, "OFF", output).ok_or("missing settings artwork")?;
        let mut pixels = Vec::new();
        buffer.render().draw(|bytes| {
            pixels = bytes.as_chunks::<4>().0.to_vec();
            Ok::<_, core::convert::Infallible>(Vec::new())
        })?;
        Ok(Self { pixels, size })
    }

    fn part(&self, area: (usize, usize, usize, usize)) -> Vec<Vec<[u8; 4]>> {
        let across = |position: usize| position.saturating_mul(self.size.0) / 1280;
        let down = |position: usize| position.saturating_mul(self.size.1) / 720;
        let (left, top, right, bottom) = area;
        (down(top)..down(bottom))
            .map(|row| {
                (across(left)..across(right))
                    .filter_map(|column| {
                        self.pixels
                            .get(row.saturating_mul(self.size.0).saturating_add(column))
                            .copied()
                    })
                    .collect()
            })
            .collect()
    }
}

fn bright(pixel: [u8; 4]) -> bool {
    pixel
        .iter()
        .zip(BORDER)
        .any(|(channel, border)| channel.saturating_sub(border) > 8)
}

const fn tile_left(col: usize, side: usize) -> usize {
    LEFT.saturating_add(col.saturating_mul(side.saturating_add(GAP)))
}

fn assert_margins_are_empty(settings: &Settings, col: usize, side: usize) -> TestResult {
    for size in OUTPUTS {
        let picture = Picture::draw(settings, size)?;
        let left = tile_left(col, side);
        let right = left.saturating_add(side);
        let bottom = TOP.saturating_add(side);
        for (start, end) in [
            (left.saturating_sub(GAP / 2), left.saturating_add(3)),
            (right.saturating_sub(3), right.saturating_add(GAP / 2)),
        ] {
            let strip = picture.part((start, TOP, end, bottom));
            assert!(!strip.is_empty(), "nothing to check at {size:?}");
            assert!(
                strip.iter().flatten().all(|pixel| !bright(*pixel)),
                "text reaches the edge of tile {col}, {side} wide, at {size:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn wide_device_names_stay_inside_their_tiles() -> TestResult {
    let wide = "W".repeat(40);
    let labels = [
        "ALL",
        "DUALSENSE WIRELESS CONTROLLER #4",
        "NETWORK RTP STREAM",
        wide.as_str(),
    ];
    let settings = input_page(&labels, Origin::Usb);
    for col in 1..labels.len() {
        assert_margins_are_empty(&settings, col, SIDE)?;
    }
    Ok(())
}

#[test]
fn the_bottom_line_of_a_tile_is_cut_by_its_measured_width() -> TestResult {
    let settings = input_page(&["ALL", "AUTO"], Origin::Streamed);
    assert_margins_are_empty(&settings, 1, SIDE)
}

#[test]
fn short_tile_names_are_drawn_whole() -> TestResult {
    for (name, cut) in [
        ("ALL", "AL"),
        ("AUTO", "AUT"),
        ("GENERIC PAD #7", "GENERIC PAD #"),
    ] {
        let whole = Picture::draw(&input_page(&[name], Origin::Usb), (1280, 720))?;
        let shorter = Picture::draw(&input_page(&[cut], Origin::Usb), (1280, 720))?;
        assert!(whole.pixels != shorter.pixels, "{name:?} loses its last letter");
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn every_caption_is_clear_of_its_tile_border(
        lines in prop::collection::vec("[A-HK-MO-UX-Z0-9]{10}", 1..=3),
    ) {
        let name = lines.join(" ");
        let mut settings = input_page(&[&name, &name], Origin::Streamed);
        for row in [0, 1] {
            settings.input.focus.row = row;
            let picture = Picture::draw(&settings, (1280, 720)).expect("input page");
            let faults = faults_of(Surface::Settings);
            prop_assert!(faults.is_empty(), "{faults:?}");
            if row == 1 {
                let gap = picture.part((100, 459, 160, 460));
                prop_assert!(gap.iter().flatten().all(|pixel| !bright(*pixel)), "ink below Enabled");
            }
        }
    }
}

#[test]
fn three_line_names_with_accents_and_parentheses_are_clear() -> TestResult {
    let names = [
        "CONTRÔLEUR (ÉTÉ), SPELKONTROLL (ÅÄÖ), ÇÉÅ (ÖÇ)",
        "ÖVERST (ÅÇ), ÅRETS (ÇÖ), ÉÅÖÇ (ÅÅ),",
        "QQQQQQQQ,;() ÅÅÅÅÅÅÅÅÅÅ ÖÖÖÖÖÖÖÖÖÖ",
    ];
    for size in [(1280, 720), (3840, 2160)] {
        for name in names {
            for origin in [Origin::Usb, Origin::Streamed] {
                let _picture = Picture::draw(&input_page(&[name], origin), size)?;
                assert_eq!(faults_of(Surface::Settings), [], "{name:?} at {size:?}");
            }
        }
    }
    Ok(())
}
