#![expect(
    clippy::tests_outside_test_module,
    reason = "acceptance checks use exact top-level names"
)]

use smithay::{
    backend::renderer::{
        element::{RenderElement, UnderlyingStorage},
        pixman::PixmanRenderer,
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
};
use tehuti::{osk::Buffer, scale};
use tehuti_core::keyboard::Keyboard;

type TestResult<T = ()> = Result<T, Box<dyn core::error::Error>>;

const OUTPUTS: [(i32, i32); 2] = [(1280, 720), (3840, 2160)];

fn keyboards() -> [Keyboard; 2] {
    let mut draft = Keyboard::default();
    draft.open();
    let mut synced = draft.clone();
    synced.set_surrounding(Some((String::new(), 0, 0)));
    assert_eq!(draft.mode_label(), "draft · not synced", "local draft");
    assert_eq!(synced.mode_label(), "synced", "application text");
    [draft, synced]
}

fn occupied_columns(keyboard: &Keyboard, size: (i32, i32)) -> TestResult<Vec<bool>> {
    let output = Output::new(
        "keyboard-test".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Tehuti".into(),
            model: "Test".into(),
        },
    );
    let mode = Mode {
        size: size.into(),
        refresh: 60_000,
    };
    let scale = scale::default_scale(size.0);
    scale::apply(&output, mode, scale);
    let mut renderer = PixmanRenderer::new()?;
    let element = Buffer::default()
        .element(&mut renderer, &output, keyboard)?
        .ok_or("missing keyboard")?;
    let Some(UnderlyingStorage::Memory(memory)) = element.underlying_storage(&mut renderer) else {
        return Err("missing keyboard pixels".into());
    };
    let width = usize::try_from(size.0)?;
    let height = usize::try_from(tehuti_core::bar::HEIGHT.saturating_mul(scale))?;
    let pixels = memory.as_chunks::<4>().0;
    let background = pixels.last().ok_or("empty keyboard")?;
    let mut occupied = vec![false; width];
    for line in pixels.rchunks_exact(width).take(height) {
        for (column, pixel) in occupied.iter_mut().zip(line) {
            *column |= pixel != background;
        }
    }
    Ok(occupied)
}

#[test]
fn the_keyboard_state_text_keeps_a_right_margin() -> TestResult {
    for size in OUTPUTS {
        for keyboard in keyboards() {
            let columns = occupied_columns(&keyboard, size)?;
            let left = columns.iter().position(|&ink| ink).ok_or("missing caret")?;
            let right = columns.iter().rev().position(|&ink| ink).ok_or("missing state")?;
            assert!(
                left > 0 && (left..left.saturating_mul(2)).contains(&right),
                "{} at {size:?} has margins of {left} and {right} pixels",
                keyboard.mode_label()
            );
        }
    }
    Ok(())
}

#[test]
fn a_long_draft_stops_before_the_state_text() -> TestResult {
    for size in OUTPUTS {
        for mut keyboard in keyboards() {
            let empty = occupied_columns(&keyboard, size)?;
            let margin = empty.iter().position(|&ink| ink).ok_or("missing caret")?;
            let state = empty
                .iter()
                .enumerate()
                .skip(empty.len() / 2)
                .find_map(|(column, &ink)| ink.then_some(column))
                .ok_or("missing state text")?;
            keyboard.dictate(&"W".repeat(512));
            keyboard.left_stick(-1000, 0);
            let full = occupied_columns(&keyboard, size)?;
            let (draft, label) = full.split_at(state);
            let gap = draft.iter().rev().take_while(|&&ink| !ink).count();
            assert!(
                (margin..margin.saturating_mul(2)).contains(&gap),
                "{} at {size:?} has a gap of {gap} pixels",
                keyboard.mode_label()
            );
            assert_eq!(label, empty.split_at(state).1, "state text changed at {size:?}");
            assert!(
                label.iter().rev().take(margin).all(|&ink| !ink),
                "long draft leaves no right margin at {size:?}"
            );
        }
    }
    Ok(())
}
