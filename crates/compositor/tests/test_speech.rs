use smithay::reexports::wayland_server::Display;
use std::{fs, path::Path};
use tehuti::{input_choice_store::Store, state::Compositor};
use tehuti_core::{dispatch::GuideStep, speech::SpeechInput};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

type TestResult<Value = ()> = Result<Value, Box<dyn core::error::Error>>;

fn press(compositor: &mut Compositor, name: ButtonName) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        compositor.handle(&Event::Button { name, state });
    }
}

fn start(display: &Display<Compositor>, root: &Path) -> TestResult<Compositor> {
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.use_driver_clock();
    compositor.load_input_choices(Store::new(root.join("config")));
    compositor.enable_speech_guide(root.join("state"));
    assert_eq!(
        compositor.settings().test_speech,
        None,
        "the guide opened before speech was ready"
    );
    compositor.speech_input(SpeechInput::Available);
    compositor.advance_time();
    Ok(compositor)
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn first_run_guide_opens_once_on_a_new_installation() -> TestResult {
    let display = Display::<Compositor>::new()?;
    let root = tempfile::tempdir()?;
    let mut compositor = start(&display, root.path())?;
    let page = compositor.settings().test_speech.as_ref().ok_or("guide absent")?;
    assert_eq!(page.guide, Some(GuideStep::Play));
    assert_eq!(start(&display, root.path())?.settings().test_speech, None);
    press(&mut compositor, ButtonName::East);
    compositor.speech_input(SpeechInput::Available);
    assert_eq!(compositor.settings().test_speech, None);
    assert_eq!(start(&display, root.path())?.settings().test_speech, None);
    for file in ["speech-engine", "bar-font", "editor/context.toml"] {
        let saved = tempfile::tempdir()?;
        let path = saved.path().join("config").join(file);
        fs::create_dir_all(path.parent().ok_or("missing parent")?)?;
        fs::write(path, "whisper")?;
        assert_eq!(
            start(&display, saved.path())?.settings().test_speech,
            None,
            "{file}"
        );
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn test_speech_shows_heard_expected_and_what_ran() -> TestResult {
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.use_driver_clock();
    compositor.handle(&Event::Speech {
        text: Text::new("configure microphone".into())?,
    });
    for button in [
        ButtonName::DpadDown,
        ButtonName::DpadRight,
        ButtonName::DpadRight,
        ButtonName::South,
    ] {
        press(&mut compositor, button);
    }
    for (fixture, heard, passed, fallback) in [
        ("speech_pass", "screenshot", true, false),
        ("speech_failure", "pop the hood", false, false),
        ("speech_fallback", "screenshot", true, true),
    ] {
        press(&mut compositor, ButtonName::South);
        compositor.show_fixture(fixture)?;
        let screen = compositor.speech_screen().ok_or("missing test page")?;
        let result = screen.trial.ok_or("missing displayed result")?;
        assert_eq!(result.transcript, heard);
        assert_eq!(screen.expected, "screenshot");
        assert_eq!(
            result.action_label().to_lowercase(),
            if passed { "screenshot" } else { "settings" }
        );
        assert_eq!(result.passed, passed);
        assert_eq!(result.time_label(), "240 ms");
        let run = result.run.ok_or("missing run details")?;
        assert_eq!(run.engine, "whisper");
        assert_eq!(run.location, "local");
        assert_eq!(run.fallback, fallback);
        check_marks(&compositor, passed, fallback)?;
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn first_run_guide_waits_until_nothing_else_is_open() -> TestResult {
    let display = Display::<Compositor>::new()?;
    let root = tempfile::tempdir()?;
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.use_driver_clock();
    compositor.load_input_choices(Store::new(root.path().join("config")));
    compositor.enable_speech_guide(root.path().join("state"));
    compositor.handle(&Event::Speech {
        text: Text::new("configure microphone".into())?,
    });
    compositor.speech_input(SpeechInput::Available);
    compositor.advance_time();
    assert_eq!(compositor.settings().test_speech, None);
    for _ in 0..3 {
        if compositor.settings().open {
            press(&mut compositor, ButtonName::East);
        }
    }
    compositor.advance_time();
    assert!(
        compositor.settings().test_speech.is_some(),
        "the guide never opened"
    );
    let unsaved = tempfile::tempdir()?;
    fs::write(unsaved.path().join("state"), "")?;
    assert_eq!(
        start(&display, unsaved.path())?.settings().test_speech,
        None,
        "a guide that cannot be remembered opened"
    );
    Ok(())
}

fn check_marks(compositor: &Compositor, passed: bool, fallback: bool) -> TestResult {
    let mut buffer = compositor.settings_buffer((1280, 720)).ok_or("missing artwork")?;
    buffer.render().draw(|pixels| {
        let colours = pixels.as_chunks::<4>().0;
        let green = [140, 228, 73, 255];
        let red = [100, 97, 255, 255];
        assert_eq!(colours.contains(&green), passed, "green check");
        assert_eq!(colours.contains(&red), !passed, "red cross");
        assert_eq!(colours.contains(&[56, 184, 255, 255]), fallback, "fallback mark");
        Ok::<_, std::io::Error>(Vec::new())
    })?;
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn guide_replays_and_uses_the_sample_for_the_talk_button() -> TestResult {
    let display = Display::<Compositor>::new()?;
    let root = tempfile::tempdir()?;
    let mut compositor = start(&display, root.path())?;
    press(&mut compositor, ButtonName::East);
    compositor.handle(&Event::Speech {
        text: Text::new("test speech".into())?,
    });
    for _ in 0..7 {
        press(&mut compositor, ButtonName::DpadRight);
    }
    press(&mut compositor, ButtonName::South);
    let play = compositor.speech_screen().ok_or("guide did not reopen")?;
    assert_eq!(play.guide, Some(GuideStep::Play));
    press(&mut compositor, ButtonName::South);
    compositor.handle(&Event::Tick {
        elapsed: core::time::Duration::from_secs(3),
    });
    compositor.show_fixture("speech_pass")?;
    let speak = compositor.speech_screen().ok_or("missing voice step")?;
    assert_eq!(speak.guide, Some(GuideStep::Speak));
    assert_eq!(speak.expected, "screenshot");
    press(&mut compositor, ButtonName::Record);
    compositor.show_fixture("speech_failure")?;
    let done = compositor.speech_screen().ok_or("missing result step")?;
    assert_eq!(done.guide, Some(GuideStep::Done));
    assert_eq!(done.expected, "screenshot");
    assert!(
        !done.trial.ok_or("missing mismatch")?.passed,
        "voice must match the sample"
    );
    press(&mut compositor, ButtonName::South);
    for _ in 0..6 {
        press(&mut compositor, ButtonName::DpadRight);
    }
    press(&mut compositor, ButtonName::Record);
    compositor.show_fixture("speech_failure")?;
    let free = compositor.speech_screen().ok_or("missing free talk")?;
    assert_eq!(free.expected, "");
    assert!(
        free.trial.ok_or("missing free take")?.passed,
        "free talk accepts any phrase"
    );
    Ok(())
}
