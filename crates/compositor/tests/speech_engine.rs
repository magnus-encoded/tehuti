use core::time::Duration;
use smithay::reexports::wayland_server::Display;
use std::{fs, path::Path, time::Instant};
use tehuti::{input_choice_store::Store, speech::SpeechProcess, state::Compositor};
use tehuti_core::{
    dispatch::{SPEECH_ENGINE_ROW, SpeechEngine},
    speech::SpeechInput,
};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

type TestResult = Result<(), Box<dyn core::error::Error>>;

const PROGRAM: &str = r"
import json, os, pathlib, signal, sys
root = pathlib.Path(sys.argv[1])
engine = os.environ['TEHUTI_SPEECH_ENGINE']
def record(event):
    with (root / 'events').open('a') as output:
        print(engine, event, os.getpid(), file=output)
def stop(*args):
    record('ended')
    sys.exit()
signal.signal(signal.SIGTERM, stop)
record('started')
if (root / 'fallback').exists():
    print(json.dumps({'warning': 'engine unavailable'}))
print(json.dumps({'ready': True}))
for line in sys.stdin:
    if 'start' in json.loads(line):
        record('capture')
";

fn press(compositor: &mut Compositor, name: ButtonName) {
    for state in [ButtonState::Released, ButtonState::Pressed] {
        compositor.handle(&Event::Button { name, state });
    }
}

fn open_engines(compositor: &mut Compositor, directory: &Path) -> TestResult {
    compositor.use_driver_clock();
    compositor.load_input_choices(Store::new(directory.to_owned()));
    compositor.handle(&Event::Speech {
        text: Text::new("configure microphone".into())?,
    });
    press(compositor, ButtonName::DpadDown);
    assert_eq!(
        compositor.settings().input.focus.row,
        SPEECH_ENGINE_ROW,
        "moving down from microphones should focus the speech engine row"
    );
    Ok(())
}

fn wait_for(compositor: &mut Compositor, done: impl Fn(&Compositor) -> bool) -> TestResult {
    let began = Instant::now();
    loop {
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(5),
        });
        if done(compositor) {
            return Ok(());
        }
        if began.elapsed() > Duration::from_secs(5) {
            return Err("timed out waiting for speech".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn start(compositor: &mut Compositor, directory: &Path) -> TestResult {
    open_engines(compositor, directory)?;
    compositor.set_speech(SpeechProcess::new(vec![
        "python3".into(),
        "-u".into(),
        "-c".into(),
        PROGRAM.into(),
        directory.into(),
    ]));
    wait_for(compositor, Compositor::speech_ready)
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn speech_engine_tile_saves_and_restarts_speech() -> TestResult {
    let root = tempfile::tempdir()?;
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    start(&mut compositor, root.path())?;
    let events = root.path().join("events");
    compositor.speech_input(SpeechInput::Press);
    wait_for(&mut compositor, |_| {
        fs::read_to_string(&events).is_ok_and(|log| log.contains("capture"))
    })?;
    press(&mut compositor, ButtonName::DpadRight);
    press(&mut compositor, ButtonName::South);
    assert_eq!(
        fs::read_to_string(root.path().join("speech-engine"))?.trim(),
        "tinyasr"
    );
    assert_eq!(compositor.visible_notice_text(), None);
    wait_for(&mut compositor, Compositor::speech_ready)?;
    let log = fs::read_to_string(events)?;
    let mut lines = log.lines();
    let pid = lines
        .next()
        .and_then(|line| line.strip_prefix("whisper started "))
        .ok_or("missing first child")?;
    assert_eq!(lines.next(), Some(format!("whisper capture {pid}").as_str()));
    assert_eq!(lines.next(), Some(format!("whisper ended {pid}").as_str()));
    let next = lines
        .next()
        .and_then(|line| line.strip_prefix("tinyasr started "))
        .ok_or("missing replacement")?;
    assert_ne!(pid, next);
    assert_eq!(compositor.visible_notice_text(), None);
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn picking_the_current_speech_engine_keeps_the_program() -> TestResult {
    let root = tempfile::tempdir()?;
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    start(&mut compositor, root.path())?;
    let events = root.path().join("events");
    let before = fs::read_to_string(&events)?;
    press(&mut compositor, ButtonName::South);
    wait_for(&mut compositor, Compositor::speech_ready)?;
    assert_eq!(fs::read_to_string(events)?, before);
    assert!(
        !root.path().join("speech-engine").exists(),
        "confirming the default must leave it unsaved"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn speech_engine_defaults_to_whisper() -> TestResult {
    let root = tempfile::tempdir()?;
    for saved in [None, Some("unknown")] {
        if let Some(value) = saved {
            fs::write(root.path().join("speech-engine"), value)?;
        }
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        open_engines(&mut compositor, root.path())?;
        assert_eq!(compositor.settings().input.speech_engine, SpeechEngine::Whisper);
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn unavailable_engine_shows_a_notice() -> TestResult {
    let root = tempfile::tempdir()?;
    fs::write(root.path().join("speech-engine"), "tinyasr")?;
    fs::write(root.path().join("fallback"), "")?;
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    start(&mut compositor, root.path())?;
    assert_eq!(compositor.settings().input.speech_engine, SpeechEngine::TinyAsr);
    assert_eq!(
        compositor.visible_notice_text().as_deref(),
        Some("tinyasr unavailable, using Whisper")
    );
    compositor.speech_input(SpeechInput::Press);
    wait_for(&mut compositor, |_| {
        fs::read_to_string(root.path().join("events")).is_ok_and(|log| log.contains("tinyasr capture"))
    })
}
