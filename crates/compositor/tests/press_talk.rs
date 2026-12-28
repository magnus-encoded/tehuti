#![expect(
    clippy::tests_outside_test_module,
    reason = "acceptance checks use exact top-level names"
)]

use core::time::Duration;
use evdev::{EventType, InputEvent, KeyCode};
use smithay::reexports::wayland_server::Display;
use tehuti::{
    controller::DpadHat,
    input::{SyntheticPad, route},
    input_choice_store::Store,
    state::Compositor,
};
use tehuti_core::{
    dispatch::{ControllerInfo, Origin},
    speech::SpeechInput,
};
use tehuti_protocol::{
    ButtonName::{
        self, DpadDown, DpadLeft, DpadRight, East, Guide, LeftBumper, Paddle3, Record, Select, South, Start,
    },
    ButtonState::{self, Pressed, Released},
    Event, Text, parse_context,
};

type TestResult<T = ()> = Result<T, Box<dyn core::error::Error>>;

struct Pads {
    compositor: Compositor,
    _display: Display<Compositor>,
    directory: tempfile::TempDir,
}

impl Pads {
    fn new(origin: Origin) -> TestResult<Self> {
        let directory = tempfile::tempdir()?;
        Store::new(directory.path().into()).set_controller_bindings(&[("one".into(), Start)].into())?;
        Self::start(directory, origin)
    }

    fn start(directory: tempfile::TempDir, origin: Origin) -> TestResult<Self> {
        let display = Display::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.use_driver_clock();
        compositor.load_input_choices(Store::new(directory.path().into()));
        compositor.configure_controllers(vec![
            ControllerInfo {
                origin,
                ..ControllerInfo::from("one")
            },
            "two".into(),
        ]);
        compositor.activate_controller("one".into());
        compositor.speech_input(SpeechInput::Available);
        Ok(Self {
            compositor,
            _display: display,
            directory,
        })
    }

    fn saved(&self) -> TestResult<serde_json::Value> {
        Ok(serde_json::from_slice(&std::fs::read(
            self.directory.path().join("controller-pressed.json"),
        )?)?)
    }

    fn recording(&self) -> bool {
        self.compositor
            .voice_bar()
            .segments()
            .iter()
            .any(|part| part.text == "Listening…")
    }

    fn send(&mut self, name: ButtonName, state: ButtonState) -> TestResult {
        if self.compositor.settings().listening_pad().is_some() {
            assert!(
                self.compositor.virtual_pad_button(name, state),
                "mirror blocks {name:?}"
            );
        }
        let mut pad = SyntheticPad::default();
        pad.push(Event::Button { name, state });
        route(&mut self.compositor, &mut pad)?;
        Ok(())
    }

    fn tap(&mut self, name: ButtonName) -> TestResult {
        self.send(name, Pressed)?;
        self.send(name, Released)
    }

    fn wait(&mut self, millis: u64) {
        self.compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(millis),
        });
    }

    fn toggle(&mut self) -> TestResult {
        self.compositor.handle(&Event::Speech {
            text: Text::new("Pop the hood.".into())?,
        });
        Ok(())
    }

    fn listen(&mut self) -> TestResult {
        self.toggle()?;
        self.tap(DpadDown)?;
        self.tap(South)?;
        self.tap(DpadDown)?;
        for _ in 0..4 {
            self.tap(DpadRight)?;
        }
        self.tap(South)?;
        assert_eq!(
            self.compositor.settings().listening_pad(),
            Some("one"),
            "the page listens"
        );
        assert!(self.message().contains("Hold a button"), "hold instruction");
        Ok(())
    }

    fn message(&self) -> &str {
        &self.compositor.settings().input.talk_message
    }

    fn learn(&mut self, name: ButtonName) -> TestResult {
        self.listen()?;
        self.send(name, Pressed)?;
        assert!(!self.recording(), "learning never records");
        self.wait(2000);
        self.send(name, Released)?;
        assert_eq!(
            self.compositor.settings().listening_pad(),
            None,
            "listening has ended"
        );
        Ok(())
    }

    fn talks(&mut self, name: ButtonName) -> TestResult {
        self.send(name, Pressed)?;
        assert!(self.recording(), "{name:?} starts speech");
        self.wait(2000);
        self.send(name, Released)?;
        assert!(!self.recording(), "{name:?} stops speech");
        Ok(())
    }

    fn focus(&mut self, passthrough: bool) -> TestResult {
        let context = parse_context(&format!(
            "app_id = 'editor'\n[pad]\npassthrough = {passthrough}\npush_to_talk = ['paddle_1']"
        ))?;
        self.compositor.set_contexts(vec![context]);
        self.compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        Ok(())
    }
}

#[test]
fn a_pressed_button_becomes_the_talk_button() -> TestResult {
    for name in [Record, Start, Paddle3] {
        let mut pads = Pads::new(Origin::Usb)?;
        pads.learn(name)?;
        pads.talks(name)?;
        pads.toggle()?;
        assert_eq!(pads.saved()?, serde_json::json!({"one": name}));
        pads.focus(false)?;
        pads.talks(name)?;
        let mut restarted = Pads::start(pads.directory, Origin::Usb)?;
        restarted.focus(true)?;
        restarted.talks(name)?;
        assert_eq!(
            Store::new(restarted.directory.path().into())
                .controller_bindings()?
                .get("one"),
            Some(&Start)
        );
    }
    Ok(())
}

#[test]
fn a_button_without_a_name_can_talk() -> TestResult {
    let mut pads = Pads::new(Origin::Bluetooth)?;
    pads.listen()?;
    let mut translator = DpadHat::default();
    let code = KeyCode::BTN_TRIGGER_HAPPY1.code();
    let edge = |value| InputEvent::new(EventType::KEY.0, code, value).destructure();
    let mut source = SyntheticPad::default();
    for value in [1, 0] {
        for event in translator.translate(&edge(value)) {
            source.push(event);
        }
        route(&mut pads.compositor, &mut source)?;
        pads.wait(2000);
    }
    assert_eq!(pads.saved()?, serde_json::json!({"one": code}));
    pads.toggle()?;
    let raw = ButtonName::PadCode(code);
    pads.talks(raw)?;
    let mut restarted = Pads::start(pads.directory, Origin::Bluetooth)?;
    restarted.focus(true)?;
    restarted.talks(raw)?;
    restarted.compositor.activate_controller("two".into());
    restarted.send(raw, Pressed)?;
    assert!(!restarted.recording(), "another pad has no binding");
    Ok(())
}

#[test]
fn a_button_that_only_taps_is_refused() -> TestResult {
    let mut pads = Pads::new(Origin::Usb)?;
    pads.listen()?;
    for millis in [0, 50] {
        pads.send(Paddle3, Pressed)?;
        pads.wait(millis);
        pads.send(Paddle3, Released)?;
    }
    assert_eq!(
        pads.message(),
        "This button only sends a tap, so it cannot be held to talk"
    );
    pads.toggle()?;
    pads.talks(Start)
}

#[test]
fn a_silent_button_names_the_connection() -> TestResult {
    for (origin, connection) in [
        (Origin::Usb, "USB"),
        (Origin::Bluetooth, "Bluetooth"),
        (Origin::Streamed, "streamed"),
    ] {
        let mut pads = Pads::new(origin)?;
        pads.listen()?;
        pads.compositor.pad_event(
            "two".into(),
            Event::Button {
                name: Paddle3,
                state: Pressed,
            },
        );
        pads.wait(2000);
        pads.compositor.pad_event(
            "two".into(),
            Event::Button {
                name: Paddle3,
                state: Released,
            },
        );
        pads.compositor.handle(&Event::Button {
            name: East,
            state: Pressed,
        });
        pads.wait(7999);
        assert_eq!(pads.compositor.settings().listening_pad(), Some("one"));
        pads.wait(1);
        assert_eq!(pads.compositor.settings().listening_pad(), None);
        for expected in [
            "Nothing arrived from that button",
            connection,
            "pad maker's app",
            "try another connection",
        ] {
            assert!(pads.message().contains(expected), "{}", pads.message());
        }
    }
    Ok(())
}

#[test]
fn a_button_held_past_the_time_limit_is_saved_on_release() -> TestResult {
    let mut pads = Pads::new(Origin::Usb)?;
    pads.listen()?;
    pads.wait(9000);
    pads.send(Paddle3, Pressed)?;
    pads.wait(2000);
    assert_eq!(pads.compositor.settings().listening_pad(), Some("one"));
    pads.send(Paddle3, Released)?;
    assert_eq!(pads.saved()?, serde_json::json!({"one": Paddle3}));
    pads.toggle()?;
    pads.talks(Paddle3)
}

#[test]
fn a_reserved_button_is_not_taken_for_talking() -> TestResult {
    let mut pads = Pads::new(Origin::Usb)?;
    pads.listen()?;
    for (button, label) in [
        (Guide, "Guide"),
        (Select, "View"),
        (South, "A"),
        (LeftBumper, "LB"),
        (DpadDown, "Down"),
    ] {
        pads.tap(button)?;
        assert!(
            pads.message().starts_with(&format!("{label} is taken")),
            "{}",
            pads.message()
        );
        assert_eq!(pads.compositor.settings().listening_pad(), Some("one"));
    }
    pads.tap(East)?;
    assert_eq!(pads.compositor.settings().listening_pad(), None);
    pads.toggle()?;
    pads.talks(Start)
}

#[test]
fn each_preset_clears_the_pressed_button_even_when_the_old_preset_matches() -> TestResult {
    for (steps, expected) in [(1, Some(Start)), (2, Some(Record)), (3, None)] {
        let mut pads = Pads::new(Origin::Usb)?;
        pads.listen()?;
        pads.send(Paddle3, Pressed)?;
        pads.wait(51);
        pads.send(Paddle3, Released)?;
        for _ in 0..steps {
            pads.tap(DpadLeft)?;
        }
        pads.tap(South)?;
        assert_eq!(pads.saved()?, serde_json::json!({}));
        assert_eq!(
            Store::new(pads.directory.path().into())
                .controller_bindings()?
                .get("one")
                .copied(),
            expected
        );
    }
    Ok(())
}

#[test]
fn a_pad_lost_while_talking_discards_the_take() -> TestResult {
    let mut pads = Pads::new(Origin::Usb)?;
    pads.learn(Paddle3)?;
    pads.toggle()?;
    pads.focus(true)?;
    pads.send(Paddle3, Pressed)?;
    pads.wait(2000);
    assert!(pads.recording(), "a take is in progress");
    pads.compositor.activate_controller("two".into());
    pads.compositor.configure_controllers(vec!["two".into()]);
    assert!(!pads.recording(), "loss ends the take with another pad connected");
    pads.send(Paddle3, Released)?;
    assert!(
        !pads
            .compositor
            .voice_bar()
            .segments()
            .iter()
            .any(|part| part.text == "Transcribing…"),
        "the lost take never goes to transcription"
    );
    pads.compositor.speech_input(SpeechInput::Transcript {
        session: 0,
        text: Text::new("Pop the hood.".into())?,
    });
    assert!(
        !pads.compositor.settings().open,
        "discarded speech cannot open settings"
    );
    Ok(())
}
