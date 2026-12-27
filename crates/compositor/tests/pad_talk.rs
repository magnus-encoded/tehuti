#![expect(
    clippy::tests_outside_test_module,
    reason = "acceptance checks use exact top-level names"
)]

use core::time::Duration;
use smithay::reexports::wayland_server::Display;
use tehuti::{
    input::{SyntheticPad, route},
    input_choice_store::Store,
    state::Compositor,
};
use tehuti_core::{
    dispatch::ControllerInfo,
    pad::{PadControls, PadFamily},
    speech::SpeechInput,
};
use tehuti_protocol::{
    ButtonName::{self, LeftBumper, Paddle3, Record, Start},
    ButtonState::{self, Pressed, Released},
    Event, parse_context,
};

type TestResult<T = ()> = Result<T, Box<dyn core::error::Error>>;

fn pad(key: &str, buttons: &[ButtonName]) -> ControllerInfo {
    ControllerInfo {
        controls: Some(PadControls {
            family: PadFamily::Letters,
            buttons: buttons.to_vec(),
        }),
        ..ControllerInfo::from(key)
    }
}

fn setup(display: &Display<Compositor>, settings: &str, pads: Vec<ControllerInfo>) -> TestResult<Compositor> {
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.use_driver_clock();
    let directory = tempfile::tempdir()?;
    let store = Store::new(directory.path().to_owned());
    store.set_controller_bindings(&[("plain".into(), Start), ("extra".into(), Record)].into())?;
    compositor.load_input_choices(store);
    let source = format!("app_id = 'editor'\n[pad]\n{settings}");
    compositor.set_contexts(vec![parse_context(&source)?]);
    compositor.configure_controllers(pads);
    compositor.speech_input(SpeechInput::Available);
    Ok(compositor)
}

fn focus(compositor: &mut Compositor, app: &str) {
    compositor.handle(&Event::Focus {
        app_id: Some(app.into()),
        title: String::new(),
    });
}

fn button(compositor: &mut Compositor, name: ButtonName, state: ButtonState) -> std::io::Result<bool> {
    let mut source = SyntheticPad::default();
    source.push(Event::Button { name, state });
    route(compositor, &mut source)?;
    Ok(compositor
        .voice_bar()
        .segments()
        .iter()
        .any(|segment| segment.text == "Listening…"))
}

const PADDLE: &str = "push_to_talk = ['paddle_3']";

#[test]
fn a_missing_talk_button_falls_back_to_the_saved_one() -> TestResult {
    let display = Display::new()?;
    let mut compositor = setup(&display, PADDLE, vec![pad("plain", &[Start, Record])])?;
    focus(&mut compositor, "editor");
    assert!(!button(&mut compositor, Record, Pressed)?, "Share stays silent");
    assert!(!button(&mut compositor, Record, Released)?, "Share released");
    assert!(
        button(&mut compositor, Start, Pressed)?,
        "saved Menu starts a take"
    );
    Ok(())
}

#[test]
fn the_fallback_talk_button_is_named_once() -> TestResult {
    let display = Display::new()?;
    let mut compositor = setup(&display, PADDLE, vec![pad("plain", &[Start, Record])])?;
    assert_eq!(compositor.visible_notice_text(), None);
    focus(&mut compositor, "editor");
    assert_eq!(
        compositor.visible_notice_text().as_deref(),
        Some("Hold Menu to talk on this pad")
    );
    compositor.handle(&Event::Tick {
        elapsed: Duration::from_secs(4),
    });
    assert_eq!(compositor.visible_notice_text(), None);
    focus(&mut compositor, "other");
    focus(&mut compositor, "editor");
    assert_eq!(compositor.visible_notice_text(), None);
    Ok(())
}

#[test]
fn a_present_talk_button_is_used_as_configured() -> TestResult {
    let display = Display::new()?;
    let mut compositor = setup(&display, PADDLE, vec![pad("new", &[Record, Paddle3])])?;
    focus(&mut compositor, "editor");
    assert_eq!(compositor.visible_notice_text(), None);
    assert!(!button(&mut compositor, Record, Pressed)?, "Share stays silent");
    assert!(!button(&mut compositor, Record, Released)?, "Share released");
    assert!(button(&mut compositor, Paddle3, Pressed)?, "paddle starts a take");
    Ok(())
}

#[test]
fn a_saved_talk_button_works_where_the_context_names_another() -> TestResult {
    let display = Display::new()?;
    let mut compositor = setup(&display, PADDLE, vec![pad("extra", &[Record, Paddle3])])?;
    focus(&mut compositor, "editor");
    assert!(
        button(&mut compositor, Record, Pressed)?,
        "saved Share starts a take"
    );
    Ok(())
}

#[test]
fn an_empty_talk_list_still_turns_talking_off() -> TestResult {
    let display = Display::new()?;
    let buttons = [Record, Start, LeftBumper, Paddle3];
    for passthrough in [false, true] {
        let settings = format!("push_to_talk = []\npassthrough = {passthrough}");
        let mut compositor = setup(&display, &settings, vec![pad("plain", &buttons)])?;
        focus(&mut compositor, "editor");
        assert_eq!(compositor.visible_notice_text(), None);
        for name in buttons {
            for state in [Pressed, Released] {
                assert!(!button(&mut compositor, name, state)?, "{name:?} {state:?}");
            }
        }
    }
    Ok(())
}

#[test]
fn a_chord_needs_every_button_on_the_active_pad_without_refocusing() -> TestResult {
    let display = Display::new()?;
    let plain = pad("plain", &[Start, LeftBumper]);
    let extra = pad("new", &[Record, LeftBumper, Paddle3]);
    for passthrough in [false, true] {
        let settings = format!("push_to_talk = ['left_bumper', 'paddle_3']\npassthrough = {passthrough}");
        let mut compositor = setup(&display, &settings, vec![extra.clone(), plain.clone()])?;
        focus(&mut compositor, "editor");
        assert_eq!(compositor.visible_notice_text(), None);
        compositor.activate_controller("plain".into());
        assert_eq!(
            compositor.visible_notice_text().as_deref(),
            Some("Hold Menu to talk on this pad")
        );
        assert!(!button(&mut compositor, LeftBumper, Pressed)?, "partial chord");
        assert!(
            !button(&mut compositor, LeftBumper, Released)?,
            "partial chord released"
        );
        assert!(
            button(&mut compositor, Start, Pressed)?,
            "Menu replaces the whole chord"
        );
        assert!(!button(&mut compositor, Start, Released)?, "Menu stops capture");
        compositor.configure_controllers(vec![extra.clone()]);
        assert!(!button(&mut compositor, LeftBumper, Pressed)?, "first member");
        assert!(button(&mut compositor, Paddle3, Pressed)?, "complete chord");
        assert!(
            !button(&mut compositor, LeftBumper, Released)?,
            "breaking the chord stops capture"
        );
    }
    Ok(())
}

#[test]
fn an_unavailable_record_alternative_returns_share_to_speech() -> TestResult {
    let display = Display::new()?;
    let settings = format!("{PADDLE}\nrecord_action = {{ keys = 'enter', force = true }}");
    let mut compositor = setup(&display, &settings, vec![pad("extra", &[Start, Record])])?;
    focus(&mut compositor, "editor");
    assert_eq!(
        compositor.visible_notice_text().as_deref(),
        Some("Hold Share to talk on this pad")
    );
    assert!(button(&mut compositor, Record, Pressed)?, "Share starts a take");
    Ok(())
}

#[test]
fn a_pad_without_a_saved_choice_uses_a_button_it_has() -> TestResult {
    let display = Display::new()?;
    let mut compositor = setup(&display, PADDLE, vec![pad("new", &[Start])])?;
    focus(&mut compositor, "editor");
    assert_eq!(
        compositor.visible_notice_text().as_deref(),
        Some("Hold Menu to talk on this pad")
    );
    assert!(button(&mut compositor, Start, Pressed)?, "Menu starts a take");
    Ok(())
}
