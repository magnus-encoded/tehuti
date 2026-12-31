#![expect(
    clippy::tests_outside_test_module,
    reason = "acceptance checks use exact top-level names"
)]

use smithay::{
    backend::renderer::pixman::PixmanRenderer,
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    utils::Transform,
};
use tehuti::text_faults::{Kind, Surface, faults_of};
use tehuti_core::{
    Level, State,
    bar::{Bar, Segment, Tone},
    keyboard::Keyboard,
    step,
    ticker::{Entry, Piece},
};
use tehuti_protocol::{ButtonName, ButtonState, Event};

type TestResult = Result<(), Box<dyn core::error::Error>>;

const ABSENT: &str = "\u{e000}";

fn output(width: i32, scale: i32) -> Output {
    let output = Output::new(
        "text-faults-test".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Tehuti".into(),
            model: "Test".into(),
        },
    );
    output.change_current_state(
        Some(Mode {
            size: (width.saturating_mul(scale), 720_i32.saturating_mul(scale)).into(),
            refresh: 60_000,
        }),
        Some(Transform::Normal),
        Some(Scale::Integer(scale)),
        None,
    );
    output
}

fn columns_bar() -> Bar {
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
        "Guide tap switches to columns"
    );
    state.bar().clone()
}

fn windows(count: usize, title: &str) -> Vec<(String, bool)> {
    (0..count)
        .map(|index| (format!("{title} {index}"), index == 0))
        .collect()
}

fn draw_bar(bar: &Bar, width: i32) -> TestResult {
    let mut buffer = tehuti::bar::Buffer::default();
    let _image = buffer
        .update(&output(width, 1), bar, "12:34")
        .ok_or("bar buffer produced no image")?;
    Ok(())
}

fn draw_keyboard(keyboard: &Keyboard) -> TestResult {
    let mut renderer = PixmanRenderer::new()?;
    let _element = tehuti::osk::Buffer::default()
        .element(&mut renderer, &output(1280, 1), keyboard)?
        .ok_or("missing keyboard")?;
    Ok(())
}

fn missing(surface: Surface) -> bool {
    faults_of(surface).iter().any(|fault| fault.kind == Kind::Missing)
}

#[test]
fn a_character_without_a_glyph_is_reported() -> TestResult {
    let _absent = tehuti::notice::notice_buffer(&format!("a{ABSENT}b"));
    assert!(
        missing(Surface::Notice),
        "notice: {:?}",
        faults_of(Surface::Notice)
    );
    let _whole = tehuti::notice::notice_buffer("Åå Øø Ææ ⏎ ← +");
    assert!(
        faults_of(Surface::Notice).is_empty(),
        "drawn whole: {:?}",
        faults_of(Surface::Notice)
    );

    draw_bar(&columns_bar().with_windows(windows(2, ABSENT)), 1280)?;
    assert!(missing(Surface::Bar), "bar: {:?}", faults_of(Surface::Bar));
    draw_bar(&columns_bar().with_windows(windows(2, "Åå Øø Ææ ⏎")), 1280)?;
    assert!(
        !missing(Surface::Bar),
        "bar drawn whole: {:?}",
        faults_of(Surface::Bar)
    );

    let entry = Entry {
        trigger: vec![Piece::Text(ABSENT.into())],
        result: vec![Piece::Key("⏎".into())],
    };
    let _strip = tehuti::ticker_strip::Strip::paint(&[entry]);
    assert!(
        missing(Surface::Ticker),
        "ticker: {:?}",
        faults_of(Surface::Ticker)
    );
    assert_eq!(
        faults_of(Surface::Ticker).len(),
        1,
        "the key symbol is known: {:?}",
        faults_of(Surface::Ticker)
    );

    let mut keyboard = Keyboard::default();
    keyboard.open();
    keyboard.dictate(ABSENT);
    draw_keyboard(&keyboard)?;
    assert!(
        missing(Surface::Keyboard),
        "keyboard: {:?}",
        faults_of(Surface::Keyboard)
    );
    let mut plain = Keyboard::default();
    plain.open();
    plain.dictate("Åå Øø Ææ");
    draw_keyboard(&plain)?;
    assert!(
        !missing(Surface::Keyboard),
        "keyboard drawn whole: {:?}",
        faults_of(Surface::Keyboard)
    );
    Ok(())
}

#[test]
fn shortened_bar_text_is_not_cut() -> TestResult {
    draw_bar(&columns_bar().with_windows(windows(3, &"W".repeat(60))), 1280)?;
    assert!(
        faults_of(Surface::Bar)
            .iter()
            .all(|fault| fault.kind != Kind::Cut),
        "bar: {:?}",
        faults_of(Surface::Bar)
    );
    Ok(())
}

#[test]
fn status_without_room_on_the_bar_is_reported() -> TestResult {
    let feedback = Segment {
        text: "listening to the words".into(),
        tone: Tone::Live,
    };
    let full = columns_bar()
        .with_windows(windows(20, "Window"))
        .with_recording(true)
        .with_muted(true)
        .with_mic_muted(true)
        .with_feedback(feedback);
    draw_bar(&full, 1280)?;
    assert!(
        faults_of(Surface::Bar)
            .iter()
            .all(|fault| fault.kind != Kind::Hidden),
        "room enough: {:?}",
        faults_of(Surface::Bar)
    );
    draw_bar(&full, 120)?;
    assert!(
        faults_of(Surface::Bar)
            .iter()
            .any(|fault| fault.kind == Kind::Hidden),
        "no room: {:?}",
        faults_of(Surface::Bar)
    );
    draw_bar(&columns_bar().with_windows(windows(20, "Window")), 300)?;
    assert!(
        faults_of(Surface::Bar)
            .iter()
            .all(|fault| fault.kind != Kind::Hidden),
        "window chips may be left out: {:?}",
        faults_of(Surface::Bar)
    );
    Ok(())
}
