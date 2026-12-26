use smithay::reexports::wayland_server::Display;
use tehuti::{
    input::{SyntheticPad, route},
    state::Compositor,
};
use tehuti_core::{
    dispatch::Page,
    pad::{PadFamily, Role},
    ticker::{Piece, Rgb, Shape},
    update::ReleaseInfo,
};
use tehuti_protocol::{
    ButtonName::{self, DpadDown, DpadRight, East, South},
    ButtonState, Event, Text,
};

type TestResult<T = ()> = Result<T, Box<dyn core::error::Error>>;

fn open_settings(display: &Display<Compositor>, family: PadFamily) -> TestResult<Compositor> {
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.set_pad_family(family);
    compositor.configure_display_modes(vec!["1280x720@60".into(), "1920x1080@60".into()], 0);
    compositor.configure_controllers(vec!["Pad".into()]);
    compositor.activate_controller("Pad".into());
    compositor.set_release_info(ReleaseInfo {
        installed: Some("v2".into()),
        previous: Some("v1".into()),
        available: None,
    });
    compositor.handle(&Event::Speech {
        text: Text::new("Pop the hood.".into())?,
    });
    assert!(compositor.settings().open, "settings opened by speech");
    Ok(compositor)
}

fn tap(compositor: &mut Compositor, buttons: &[ButtonName]) -> std::io::Result<()> {
    let mut pad = SyntheticPad::default();
    for &name in buttons {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button { name, state });
        }
    }
    route(compositor, &mut pad)
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs this test by its exact name"
)]
fn settings_footer_pieces_name_no_button_in_text() -> TestResult {
    let display = Display::new()?;
    let mut compositor = open_settings(&display, PadFamily::Letters)?;
    for (page, buttons) in [
        (Page::Categories, &[][..]),
        (Page::Display, &[South]),
        (Page::Input, &[East, DpadDown, South]),
        (Page::Wallpaper, &[East, DpadDown, South]),
        (Page::Updates, &[East, DpadDown, South, DpadDown]),
    ] {
        tap(&mut compositor, buttons)?;
        assert_eq!(compositor.settings().page, page);
        let pieces = compositor.settings().button_hint();
        for piece in &pieces {
            if let Piece::Text(text) | Piece::Dim(text) = piece {
                for label in ["D-PAD", "A:", "B:"] {
                    assert!(!text.to_uppercase().contains(label), "{page:?} has {text:?}");
                }
            }
        }
        for role in [Role::Confirm, Role::Back] {
            assert!(
                pieces.contains(&PadFamily::Letters.glyph(role)),
                "{page:?} lacks {role:?}"
            );
        }
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs this test by its exact name"
)]
fn settings_footer_follows_the_pad_family() -> TestResult {
    let display = Display::new()?;
    for (family, confirm, back) in [
        (PadFamily::Letters, Shape::Disc('A'), Shape::Disc('B')),
        (PadFamily::Symbols, Shape::Cross, Shape::Ring),
    ] {
        let compositor = open_settings(&display, family)?;
        let pieces = compositor.settings().button_hint();
        let shapes: Vec<_> = pieces
            .iter()
            .filter_map(|piece| {
                if let Piece::Glyph { shape, .. } = piece {
                    Some(*shape)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(shapes, [Shape::NeutralDpad, confirm, back], "{family:?}");
    }
    Ok(())
}

fn words(compositor: &Compositor) -> Vec<String> {
    compositor
        .settings()
        .button_hint()
        .into_iter()
        .filter_map(|piece| {
            if let Piece::Text(word) = piece {
                Some(word)
            } else {
                None
            }
        })
        .collect()
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs this test by its exact name"
)]
fn settings_footer_keeps_its_words_in_every_state() -> TestResult {
    let display = Display::new()?;
    let mut compositor = open_settings(&display, PadFamily::Letters)?;
    assert_eq!(words(&compositor), ["Move", "Open", "Close"]);
    tap(&mut compositor, &[South])?;
    assert_eq!(words(&compositor), ["Move", "Apply", "Back"]);
    tap(&mut compositor, &[DpadRight, South])?;
    compositor.display_mode_applied(Some(1));
    assert_eq!(words(&compositor), ["Keep this mode"]);
    assert!(
        row(&compositor, 604, "countdown.png")?.contains(&GREEN),
        "countdown has a drawn A"
    );
    tap(&mut compositor, &[South, DpadDown, DpadDown, DpadDown, DpadDown])?;
    assert_eq!(words(&compositor), ["Move (1/6)", "Add/remove", "Order", "Back"]);
    let corner = compositor.settings().button_hint();
    assert!(
        corner.contains(&Piece::Chip("LB".into())),
        "left bumper orders tiles"
    );
    assert!(
        corner.contains(&Piece::Chip("RB".into())),
        "right bumper orders tiles"
    );
    tap(&mut compositor, &[East, DpadDown, South])?;
    assert_eq!(words(&compositor), ["Move", "Apply", "Back"]);
    tap(&mut compositor, &[South])?;
    assert_eq!(words(&compositor), ["Disable the pad in use", "Keep it"]);
    tap(&mut compositor, &[East, East, DpadDown, South])?;
    assert_eq!(words(&compositor), ["Preview", "Save", "Cancel"]);
    tap(&mut compositor, &[East, DpadDown, South])?;
    assert_eq!(words(&compositor), ["Move / Choose", "Back"]);
    for _ in 0..2 {
        tap(&mut compositor, &[DpadDown])?;
        assert_eq!(words(&compositor), ["Move", "Select", "Back"]);
    }
    tap(&mut compositor, &[DpadDown])?;
    assert_eq!(words(&compositor), ["Move", "Roll back", "Back"]);
    tap(&mut compositor, &[South])?;
    assert_eq!(words(&compositor), ["Confirm previous version", "Cancel"]);
    Ok(())
}

const GREEN: [u8; 4] = [80, 175, 76, 255];

fn row(compositor: &Compositor, top: usize, screenshot: &str) -> TestResult<Vec<[u8; 4]>> {
    let mut buffer = compositor
        .settings_buffer((1280, 720))
        .ok_or("missing settings")?;
    let mut pixels = Vec::new();
    buffer.render().draw(|bytes| {
        pixels.extend_from_slice(bytes.as_chunks::<4>().0);
        Ok::<_, std::io::Error>(Vec::new())
    })?;
    if let Some(directory) = std::env::var_os("SHOT_DIR") {
        let path = std::path::Path::new(&directory).join(screenshot);
        let rgba: Vec<_> = pixels
            .iter()
            .flat_map(|&[blue, green, red, alpha]| [red, green, blue, alpha])
            .collect();
        image::save_buffer(path, &rgba, 1280, 720, image::ColorType::Rgba8)?;
    }
    Ok(pixels
        .into_iter()
        .skip(top.saturating_mul(1280))
        .take(30 * 1280)
        .collect())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs this test by its exact name"
)]
fn settings_footer_draws_its_buttons() -> TestResult {
    let display = Display::new()?;
    let mut compositor = open_settings(&display, PadFamily::Symbols)?;
    let symbols = row(&compositor, 654, "settings-symbols.png")?;
    assert!(symbols.contains(&[232, 178, 124, 255]), "blue cross");
    compositor.set_pad_family(PadFamily::Letters);
    tap(&mut compositor, &[ButtonName::DpadUp])?;
    let letters = row(&compositor, 654, "settings.png")?;
    assert_ne!(letters, symbols, "switching pads redraws the same footer");
    assert!(letters.contains(&GREEN), "green A disc");
    let Rgb(red, green, blue) = Rgb::WHITE;
    let centre = letters
        .chunks_exact(1280)
        .nth(15)
        .ok_or("missing middle of row")?;
    assert_eq!(
        centre.get(80..110),
        Some([[blue, green, red, 255]; 30].as_slice()),
        "horizontal D-pad arm"
    );
    for scanline in letters.chunks_exact(1280) {
        assert_eq!(
            scanline.get(95),
            Some(&[blue, green, red, 255]),
            "vertical D-pad arm"
        );
    }
    Ok(())
}
