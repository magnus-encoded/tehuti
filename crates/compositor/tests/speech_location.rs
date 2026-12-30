use core::time::Duration;
use smithay::reexports::wayland_server::Display;
use std::{fs, path::Path, time::Instant};
use tehuti::{input_choice_store::Store, speech::SpeechProcess, state::Compositor};
use tehuti_core::{
    dispatch::{InputSettings, SPEECH_ENGINE_ROW, SPEECH_LOCATION_ROW, SpeechLocation},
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

const REMOTE_NO: &str = "[remote]\nno = \"/run/user/1000/recogniser.sock\"\n";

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

fn with_remote_language(directory: &Path) -> TestResult {
    fs::write(directory.join("speech.toml"), REMOTE_NO)?;
    Ok(())
}

fn started(log: &str) -> usize {
    log.lines().filter(|line| line.contains(" started ")).count()
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn speech_location_row_needs_a_remote_language() -> TestResult {
    let root = tempfile::tempdir()?;
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    open_engines(&mut compositor, root.path())?;
    assert_eq!(compositor.settings().input.rows()[SPEECH_LOCATION_ROW], 0);
    press(&mut compositor, ButtonName::DpadDown);
    assert_eq!(
        compositor.settings().input.focus.row,
        InputSettings::MODALITY_LOG_ROW,
        "moving down skips the absent row"
    );

    fs::write(
        root.path().join("speech.toml"),
        "[remote]\nBAD = \"/a\"\nno = 3\n",
    )?;
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    open_engines(&mut compositor, root.path())?;
    assert_eq!(compositor.settings().input.rows()[SPEECH_LOCATION_ROW], 0);

    with_remote_language(root.path())?;
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    open_engines(&mut compositor, root.path())?;
    assert_eq!(compositor.settings().input.rows()[SPEECH_LOCATION_ROW], 2);
    assert_eq!(compositor.settings().input.remote_languages, ["no"]);
    press(&mut compositor, ButtonName::DpadDown);
    assert_eq!(compositor.settings().input.focus.row, SPEECH_LOCATION_ROW);
    press(&mut compositor, ButtonName::DpadDown);
    assert_eq!(
        compositor.settings().input.focus.row,
        InputSettings::MODALITY_LOG_ROW,
        "the rows below stay reachable"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn speech_location_tile_saves_without_a_restart() -> TestResult {
    let root = tempfile::tempdir()?;
    with_remote_language(root.path())?;
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    start(&mut compositor, root.path())?;
    let events = root.path().join("events");
    let before = fs::read_to_string(&events)?;
    assert_eq!(started(&before), 1);
    press(&mut compositor, ButtonName::DpadDown);
    assert_eq!(compositor.settings().input.focus.row, SPEECH_LOCATION_ROW);
    press(&mut compositor, ButtonName::South);
    assert_eq!(
        fs::read_to_string(root.path().join("speech-location"))?.trim(),
        "local"
    );
    assert_eq!(compositor.settings().input.speech_location, SpeechLocation::Local);
    compositor.speech_input(SpeechInput::Press);
    wait_for(&mut compositor, |_| {
        fs::read_to_string(&events).is_ok_and(|log| log.contains("capture"))
    })?;
    let log = fs::read_to_string(&events)?;
    assert_eq!(started(&log), 1, "the same process keeps running");
    assert!(!log.contains("ended"), "the process is not stopped");
    assert_eq!(compositor.visible_notice_text(), None);
    press(&mut compositor, ButtonName::DpadRight);
    press(&mut compositor, ButtonName::South);
    assert_eq!(
        fs::read_to_string(root.path().join("speech-location"))?.trim(),
        "remote"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn speech_location_defaults_to_remote() -> TestResult {
    let root = tempfile::tempdir()?;
    with_remote_language(root.path())?;
    for saved in [None, Some("unknown")] {
        if let Some(value) = saved {
            fs::write(root.path().join("speech-location"), value)?;
        }
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        open_engines(&mut compositor, root.path())?;
        assert_eq!(
            compositor.settings().input.speech_location,
            SpeechLocation::Remote
        );
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn engine_change_keeps_the_location() -> TestResult {
    let root = tempfile::tempdir()?;
    with_remote_language(root.path())?;
    fs::write(root.path().join("speech-location"), "local\n")?;
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    start(&mut compositor, root.path())?;
    press(&mut compositor, ButtonName::DpadRight);
    press(&mut compositor, ButtonName::South);
    assert_eq!(
        fs::read_to_string(root.path().join("speech-engine"))?.trim(),
        "tinyasr"
    );
    wait_for(&mut compositor, Compositor::speech_ready)?;
    assert_eq!(
        fs::read_to_string(root.path().join("speech-location"))?,
        "local\n"
    );
    assert_eq!(compositor.settings().input.speech_location, SpeechLocation::Local);
    Ok(())
}
