use core::time::Duration;
use std::time::Instant;

use smithay::reexports::wayland_server::Display;
use tehuti::{
    input::{SyntheticPad, route},
    speech::SpeechProcess,
    state::Compositor,
};
use tehuti_core::{
    bar::{Segment, Tone},
    speech::{SpeechEffect, SpeechFailure, SpeechInput, SpeechState, speech_step},
};
use tehuti_protocol::{ButtonName, ButtonState, Event};

type TestResult = Result<(), Box<dyn core::error::Error>>;

fn fake_sidecar(source: &str) -> SpeechProcess {
    SpeechProcess::new(vec!["python3".into(), "-u".into(), "-c".into(), source.into()])
}

fn wait_for_input(process: &mut SpeechProcess, expected: &SpeechInput) -> TestResult {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(3))
        .ok_or("deadline overflow")?;
    loop {
        if process.poll(Duration::ZERO).contains(expected) {
            return Ok(());
        }
        assert!(Instant::now() < deadline, "sidecar did not emit {expected:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_until(
    compositor: &mut Compositor,
    mut done: impl FnMut(&Compositor) -> bool,
    message: &str,
) -> TestResult {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(3))
        .ok_or("deadline overflow")?;
    while !done(compositor) {
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(10),
        });
        assert!(Instant::now() < deadline, "{message}");
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn a_failed_recorder_is_not_shown_as_a_silent_microphone() -> TestResult {
    let display: Display<Compositor> = Display::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.set_speech(fake_sidecar(
        r"import sys,json
print(json.dumps({'ready':True}),flush=True)
errors={0:'recorder failed',1:'silent'}
for line in sys.stdin:
 c=json.loads(line)
 if 'stop' in c and c['transcribe']:
  print(json.dumps({'session':c['stop'],'error':errors[c['stop']]}),flush=True)
",
    ));
    wait_until(
        &mut compositor,
        Compositor::speech_ready,
        "speech sidecar did not become ready",
    )?;

    let mut pad = SyntheticPad::default();
    for (expected_bar, forbidden_bar, expected_notice) in [
        ("Recorder failed", "Mic silent", "RECORDER FAILED"),
        ("Mic silent", "Recorder failed", "MIC SILENT"),
    ] {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button {
                name: ButtonName::Record,
                state,
            });
            pad.push(Event::Tick {
                elapsed: Duration::from_millis(300),
            });
        }
        route(&mut compositor, &mut pad)?;
        let target = Segment {
            text: expected_bar.into(),
            tone: Tone::Error,
        };
        wait_until(
            &mut compositor,
            |state| state.voice_bar().segments().contains(&target),
            expected_bar,
        )?;
        let segments = compositor.voice_bar().segments();
        assert!(
            segments.contains(&target),
            "expected {expected_bar} in {segments:?}"
        );
        assert!(
            !segments.iter().any(|segment| segment.text == forbidden_bar),
            "unexpected {forbidden_bar} in {segments:?}"
        );
        assert_eq!(compositor.visible_notice_text().as_deref(), Some(expected_notice));
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn the_recorder_failed_reply_has_its_own_failure() -> TestResult {
    for (session, reply_error, expected_reason) in [
        (0_u64, "recorder failed", SpeechFailure::Recorder),
        (1_u64, "silent", SpeechFailure::Silent),
        (2_u64, "model failed", SpeechFailure::Transcription),
    ] {
        let script = format!(
            "import sys,json\nprint(json.dumps({{'ready':True}}),flush=True)\nfor line in sys.stdin:\n c=json.loads(line)\n if 'stop' in c and c['transcribe']:\n  print(json.dumps({{'session':c['stop'],'error':{reply_error:?}}}),flush=True)\n"
        );
        let mut process = fake_sidecar(&script);
        wait_for_input(&mut process, &SpeechInput::Available)?;

        let mut state = SpeechState::default();
        (state, _) = speech_step(state, SpeechInput::Available);
        for _ in 0..session {
            (state, _) = speech_step(state, SpeechInput::Press);
            (state, _) = speech_step(state, SpeechInput::Release);
            (state, _) = speech_step(state, SpeechInput::Cancel);
        }
        let (pressed_state, start_effects) = speech_step(state, SpeechInput::Press);
        for effect in &start_effects {
            process.send(effect)?;
        }
        let (released_state, stop_effects) = speech_step(pressed_state, SpeechInput::Release);
        assert!(released_state.awaits(session));
        for effect in &stop_effects {
            process.send(effect)?;
        }

        let expected_input = SpeechInput::Failed {
            session,
            reason: expected_reason,
        };
        wait_for_input(&mut process, &expected_input)?;
        let (final_state, final_effects) = speech_step(released_state, expected_input);
        assert_eq!(
            final_effects,
            vec![SpeechEffect::Failed {
                session,
                reason: expected_reason,
            }]
        );
        assert!(!final_state.awaits(session));
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn no_microphone_is_not_shown_as_a_silent_one() -> TestResult {
    let display: Display<Compositor> = Display::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.set_speech(fake_sidecar(
        r"import sys,json
print(json.dumps({'ready':True}),flush=True)
errors=iter(['no microphone','silent'])
for line in sys.stdin:
 c=json.loads(line)
 if 'stop' in c and c['transcribe']:
  print(json.dumps({'session':c['stop'],'error':next(errors)}),flush=True)
",
    ));
    wait_until(
        &mut compositor,
        Compositor::speech_ready,
        "speech sidecar did not become ready",
    )?;

    let mut pad = SyntheticPad::default();
    for (label, notice) in [("No microphone", "NO MICROPHONE"), ("Mic silent", "MIC SILENT")] {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            pad.push(Event::Button {
                name: ButtonName::Record,
                state,
            });
            pad.push(Event::Tick {
                elapsed: Duration::from_millis(300),
            });
        }
        route(&mut compositor, &mut pad)?;
        let expected = Segment {
            text: label.into(),
            tone: Tone::Error,
        };
        wait_until(
            &mut compositor,
            |state| state.voice_bar().segments().contains(&expected),
            label,
        )?;
        assert_eq!(compositor.visible_notice_text().as_deref(), Some(notice));
    }
    Ok(())
}
