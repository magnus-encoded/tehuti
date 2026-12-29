use core::time::Duration;
use std::{fs, path::Path, time::Instant};

use smithay::reexports::wayland_server::Display;
use tehuti::{
    input::{SyntheticPad, route},
    speech::SpeechProcess,
    state::Compositor,
};
use tehuti_protocol::{ButtonName, ButtonState, Event, parse_context};

type TestResult = Result<(), Box<dyn core::error::Error>>;

fn program(directory: &Path, ready_on: &[u8]) -> SpeechProcess {
    let source = r#"import json, pathlib, sys
directory = pathlib.Path(sys.argv[1])
starts = directory / 'starts'
with starts.open('a') as output:
    output.write('start\n')
attempt = len(starts.read_text().splitlines())
if str(attempt) not in sys.argv[2:]:
    print('loading\n' + ('x' * 99 + '\n') * 900, file=sys.stderr)
    print(f'model missing on try {attempt}', file=sys.stderr, end='')
    sys.exit(1)
print('{"ready":true}')
for line in sys.stdin:
    command = json.loads(line)
    if 'vocabulary' in command:
        continue
    with (directory / 'capture').open('a') as output:
        output.write(line)
    if attempt == 1:
        sys.exit(1)
    if command.get('transcribe'):
        print(json.dumps({'session':command['stop'], 'text':'confirm'}))
"#;
    let mut command = vec![
        "python3".into(),
        "-u".into(),
        "-c".into(),
        source.into(),
        directory.as_os_str().to_owned(),
    ];
    command.extend(
        ready_on
            .iter()
            .map(|attempt| std::ffi::OsString::from(attempt.to_string())),
    );
    SpeechProcess::new(command)
}

fn talk(compositor: &mut Compositor, state: ButtonState) -> TestResult {
    let mut pad = SyntheticPad::default();
    pad.push(Event::Button {
        name: ButtonName::Record,
        state,
    });
    route(compositor, &mut pad)?;
    Ok(())
}

fn wait_until(compositor: &mut Compositor, done: impl Fn(&Compositor) -> bool) -> TestResult {
    let start = Instant::now();
    while !done(compositor) {
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(100),
        });
        if start.elapsed() >= Duration::from_secs(8) {
            return Err(format!(
                "speech timed out with notice {:?}",
                compositor.visible_notice_text()
            )
            .into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn wait_for_notice(compositor: &mut Compositor, text: &str) -> TestResult {
    wait_until(compositor, |state| {
        state.visible_notice_text().as_deref() == Some(text)
    })
}

fn stays_stopped(compositor: &mut Compositor, directory: &Path, expected: usize) -> TestResult {
    for _ in 0..50 {
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_secs(31),
        });
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        fs::read_to_string(directory.join("starts"))?.lines().count(),
        expected,
        "the number of starts must stay fixed until the next talk press"
    );
    assert!(!compositor.speech_ready(), "speech restarted on its own");
    Ok(())
}

#[test]
#[expect(clippy::tests_outside_test_module, reason = "exact acceptance test name")]
fn speech_that_never_started_stops_after_three_tries() -> TestResult {
    let display: Display<Compositor> = Display::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    let directory = tempfile::tempdir()?;
    compositor.set_speech(program(directory.path(), &[]));
    wait_until(&mut compositor, |state| state.visible_notice_text().is_some())?;
    stays_stopped(&mut compositor, directory.path(), 3)
}

#[test]
#[expect(clippy::tests_outside_test_module, reason = "exact acceptance test name")]
fn the_speech_notice_gives_the_reason() -> TestResult {
    let display: Display<Compositor> = Display::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    let directory = tempfile::tempdir()?;
    compositor.set_speech(program(directory.path(), &[]));
    wait_until(&mut compositor, |state| state.visible_notice_text().is_some())?;
    assert_eq!(
        compositor.visible_notice_text().as_deref(),
        Some("Speech could not start: model missing on try 3")
    );
    compositor.set_speech(SpeechProcess::new(vec![
        directory.path().join("missing").into_os_string(),
    ]));
    wait_for_notice(&mut compositor, "Speech program not found")
}

#[test]
#[expect(clippy::tests_outside_test_module, reason = "exact acceptance test name")]
fn push_to_talk_tries_failed_speech_once_more() -> TestResult {
    let display: Display<Compositor> = Display::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    let directory = tempfile::tempdir()?;
    compositor.set_contexts(vec![parse_context(
        "app_id = 'test'\n[buttons]\n[speech]\nconfirm = { notify = 'Confirmed' }",
    )?]);
    compositor.handle(&Event::Focus {
        app_id: Some("test".into()),
        title: String::new(),
    });
    compositor.set_speech(program(directory.path(), &[5]));
    wait_for_notice(&mut compositor, "Speech could not start: model missing on try 3")?;
    talk(&mut compositor, ButtonState::Pressed)?;
    wait_for_notice(&mut compositor, "Speech could not start: model missing on try 4")?;
    talk(&mut compositor, ButtonState::Pressed)?;
    stays_stopped(&mut compositor, directory.path(), 4)?;
    talk(&mut compositor, ButtonState::Released)?;
    talk(&mut compositor, ButtonState::Pressed)?;
    wait_until(&mut compositor, Compositor::speech_ready)?;
    talk(&mut compositor, ButtonState::Released)?;
    talk(&mut compositor, ButtonState::Pressed)?;
    compositor.handle(&Event::Tick {
        elapsed: Duration::from_millis(300),
    });
    talk(&mut compositor, ButtonState::Released)?;
    wait_for_notice(&mut compositor, "Confirmed")?;
    let capture = fs::read_to_string(directory.path().join("capture"))?;
    let commands = capture
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<Vec<serde_json::Value>, _>>()?;
    assert_eq!(commands.len(), 2, "only the fresh press captures: {commands:?}");
    assert_eq!(
        commands.first().and_then(|command| command.get("start")),
        Some(&serde_json::json!(0))
    );
    assert_eq!(
        commands.last(),
        Some(&serde_json::json!({"stop":0,"transcribe":true}))
    );
    Ok(())
}

#[test]
#[expect(clippy::tests_outside_test_module, reason = "exact acceptance test name")]
fn speech_that_has_worked_is_restarted_after_a_failure() -> TestResult {
    let display: Display<Compositor> = Display::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    let directory = tempfile::tempdir()?;
    compositor.set_speech(program(directory.path(), &[1, 5]));
    wait_until(&mut compositor, Compositor::speech_ready)?;
    talk(&mut compositor, ButtonState::Pressed)?;
    wait_for_notice(&mut compositor, "Speech is down, restarting")?;
    wait_until(&mut compositor, Compositor::speech_ready)?;
    assert_eq!(
        compositor.visible_notice_text().as_deref(),
        Some("Speech is back")
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("starts"))?
            .lines()
            .count(),
        5
    );
    Ok(())
}
