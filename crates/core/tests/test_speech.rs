use core::{error::Error, time::Duration};
use tehuti_core::{
    SpeechOutcome, State,
    choice::{Choice, Entry},
    dispatch::{self, Effect, Input},
    speech::{SpeechEffect, SpeechFailure, SpeechInput},
};
use tehuti_protocol::{Action, ButtonName, ButtonState, Event, Text, parse_context};

type TestResult<Value = ()> = Result<Value, Box<dyn Error>>;

fn send(state: &mut dispatch::State, mut input: Input) -> Vec<Effect> {
    let depth = state.busy();
    let mut seen = Vec::new();
    loop {
        let effects;
        (*state, effects) = dispatch::step(core::mem::take(state), input);
        input = Input::Resume;
        for effect in effects {
            if effect == Effect::Supervise {
                input = Input::Supervised(Vec::new());
            } else if matches!(effect, Effect::PollSpeech(_)) {
                input = Input::SpeechPolled(Vec::new());
            } else if matches!(effect, Effect::SpeechCommand(_)) {
                input = Input::SpeechSent(true);
            } else if let Effect::QueryPlugin(event) = &effect {
                input = Input::PluginActive(
                    matches!(event, Event::Speech { text } if text.as_str().starts_with("recordnote")),
                );
            } else if matches!(effect, Effect::DispatchPlugin { .. }) {
                input = Input::PluginRequest(None);
            } else if let Effect::Handle(event) = &effect {
                seen.extend(send(state, event_input(event.clone())));
            }
            seen.push(effect);
        }
        if state.busy() <= depth {
            return seen;
        }
    }
}

const fn event_input(event: Event) -> Input {
    Input::Event {
        event,
        elapsed: Duration::ZERO,
    }
}

fn unsettled(effects: &[Effect]) -> Vec<&Effect> {
    effects
        .iter()
        .filter(|effect| !matches!(effect, Effect::SpeechRouted { .. }))
        .collect()
}

fn outcomes(effects: &[Effect]) -> Vec<(Option<u64>, SpeechOutcome)> {
    effects
        .iter()
        .filter_map(|effect| {
            if let Effect::SpeechRouted { number, outcome, .. } = effect {
                Some((*number, outcome.clone()))
            } else {
                None
            }
        })
        .collect()
}

fn say(state: &mut dispatch::State, phrase: &str) -> TestResult<Vec<Effect>> {
    let text = Text::new(phrase.into())?;
    Ok(send(state, event_input(Event::Speech { text })))
}

const fn tick() -> Input {
    Input::Tick {
        elapsed: Duration::from_secs(1),
    }
}

const fn button(name: ButtonName, state: ButtonState) -> Input {
    event_input(Event::Button { name, state })
}

fn open() -> TestResult<dispatch::State> {
    let context = parse_context(
        "app_id = 'editor'\n[speech]\nclose = { close = 'focused' }\nwrite = { text = 'word' }",
    )?;
    let (mut core, _) = tehuti_core::step(
        State::with_contexts(vec![context]),
        &Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        },
    );
    core.set_window_focused(true);
    let mut state = dispatch::State::new(core);
    drop(send(&mut state, Input::Speech(SpeechInput::Available)));
    drop(send(
        &mut state,
        event_input(Event::Speech {
            text: Text::new("test speech".into())?,
        }),
    ));
    assert!(
        state.settings().test_speech.is_some(),
        "voice opens the test page"
    );
    Ok(state)
}

fn take(state: &mut dispatch::State) -> TestResult<u64> {
    let started = send(state, Input::Speech(SpeechInput::Press));
    let session = started
        .iter()
        .find_map(|effect| {
            if let Effect::SpeechCommand(SpeechEffect::Start { session }) = effect {
                Some(*session)
            } else {
                None
            }
        })
        .ok_or("no capture")?;
    drop(send(
        state,
        Input::Tick {
            elapsed: Duration::from_secs(1),
        },
    ));
    let stopped = send(state, Input::Speech(SpeechInput::Release));
    assert!(
        stopped.contains(&Effect::SpeechCommand(SpeechEffect::Stop {
            session,
            transcribe: true
        })),
        "release submits the take"
    );
    Ok(session)
}

fn leave(state: &mut dispatch::State) {
    for button in [ButtonState::Pressed, ButtonState::Released] {
        drop(send(
            state,
            event_input(Event::Button {
                name: ButtonName::East,
                state: button,
            }),
        ));
    }
    assert_eq!(state.settings().test_speech, None, "B did not leave the page");
}

fn transcript(session: u64, phrase: &str) -> TestResult<SpeechInput> {
    Ok(SpeechInput::Transcript {
        session,
        text: Text::new(phrase.into())?,
    })
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn test_speech_never_runs_an_action() -> TestResult {
    let mut state = open()?;
    for phrase in ["close", "write", "recordnote today", "screenshot"] {
        let routed = say(&mut state, phrase)?;
        let baseline = say(&mut state, "zebra umbrella")?;
        assert_eq!(unsettled(&routed), unsettled(&baseline), "{phrase} was routed");
        assert_eq!(
            outcomes(&routed),
            vec![(None, SpeechOutcome::NoEffect)],
            "{phrase} does nothing and is recorded nowhere"
        );
        assert_eq!(outcomes(&routed), outcomes(&baseline), "{phrase} was routed");
        assert!(
            !routed.iter().any(|effect| matches!(effect, Effect::Apply(_))),
            "{phrase} acted"
        );
        let session = take(&mut state)?;
        let result = transcript(session, phrase)?;
        let wrong = transcript(session.saturating_add(1), "close")?;
        assert!(
            send(&mut state, Input::Speech(wrong)).is_empty(),
            "wrong session escaped"
        );
        let effects = send(&mut state, Input::Speech(result.clone()));
        assert!(effects.is_empty(), "{phrase} escaped the page as {effects:?}");
        let page = state.settings().test_speech.as_ref().ok_or("page closed")?;
        assert_eq!(page.result.as_ref(), Some(&result));
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn late_result_after_leaving_is_ignored() -> TestResult {
    let mut state = open()?;
    let session = take(&mut state)?;
    leave(&mut state);
    let effects = send(&mut state, Input::Speech(transcript(session, "close")?));
    assert!(effects.is_empty(), "late result escaped as {effects:?}");
    assert_eq!(state.settings().test_speech, None);
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn live_speech_works_again_after_the_page_closes() -> TestResult {
    let mut state = open()?;
    let old = take(&mut state)?;
    leave(&mut state);
    let session = take(&mut state)?;
    assert_ne!(old, session);
    let ignored = send(&mut state, Input::Speech(transcript(old, "write")?));
    assert!(ignored.is_empty(), "late test result reached the live take");
    let effects = send(&mut state, Input::Speech(transcript(session, "close")?));
    assert!(
        effects.contains(&Effect::Apply(Action::Close)),
        "live take must close the window: {effects:?}"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn opening_a_test_stops_live_capture_and_keeps_interims_and_failures_local() -> TestResult {
    let mut state = dispatch::State::default();
    drop(send(&mut state, Input::Speech(SpeechInput::Available)));
    drop(send(&mut state, Input::Speech(SpeechInput::Press)));
    let effects = send(
        &mut state,
        event_input(Event::Speech {
            text: Text::new("test tale".into())?,
        }),
    );
    assert!(
        effects.contains(&Effect::SpeechCommand(SpeechEffect::Stop {
            session: 0,
            transcribe: false
        })),
        "live recording still active"
    );
    let session = take(&mut state)?;
    let interim = SpeechInput::Interim {
        session,
        text: Text::new("close".into())?,
    };
    assert!(
        send(&mut state, Input::Speech(interim)).is_empty(),
        "interim escaped"
    );
    let page = state.settings().test_speech.as_ref().ok_or("page closed")?;
    assert_eq!(page.interim, "close");
    let failure = SpeechInput::Failed {
        session,
        reason: SpeechFailure::Recorder,
    };
    assert!(
        send(&mut state, Input::Speech(failure.clone())).is_empty(),
        "failure escaped"
    );
    let shown = state.settings().test_speech.as_ref().ok_or("page closed")?;
    assert_eq!(shown.result.as_ref(), Some(&failure));
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn a_question_closes_the_page_and_gets_the_answer() -> TestResult {
    let mut state = open()?;
    let session = take(&mut state)?;
    let question = Choice::yes_no("RESTART?", Entry::new("YES"), Entry::new("NO"));
    drop(send(&mut state, Input::Choice(Box::new(question))));
    drop(send(&mut state, tick()));
    assert_eq!(state.settings().test_speech, None);
    let phrase = event_input(Event::Speech {
        text: Text::new("test speech".into())?,
    });
    drop(send(&mut state, phrase));
    assert_eq!(state.settings().test_speech, None, "the page covered a question");
    drop(send(&mut state, button(ButtonName::South, ButtonState::Pressed)));
    assert!(
        !state.choice().is_some_and(tehuti_core::choice::Open::is_open),
        "the question did not get its answer"
    );
    assert!(
        send(&mut state, Input::Speech(transcript(session, "close")?)).is_empty(),
        "late result escaped"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn the_guide_button_works_on_the_page() -> TestResult {
    let mut state = open()?;
    drop(send(&mut state, button(ButtonName::Guide, ButtonState::Pressed)));
    drop(send(&mut state, tick()));
    drop(send(&mut state, button(ButtonName::Guide, ButtonState::Released)));
    drop(send(&mut state, tick()));
    assert!(state.core().menu().is_some(), "the system menu did not open");
    assert_eq!(state.settings().test_speech, None);
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn a_button_held_from_before_the_page_is_released() -> TestResult {
    let mut state = open()?;
    leave(&mut state);
    drop(send(&mut state, button(ButtonName::Guide, ButtonState::Pressed)));
    let phrase = event_input(Event::Speech {
        text: Text::new("test speech".into())?,
    });
    drop(send(&mut state, phrase));
    assert!(state.settings().test_speech.is_some(), "the page did not open");
    drop(send(&mut state, button(ButtonName::Guide, ButtonState::Released)));
    assert!(!state.core().guide_held(), "the guide button stuck");
    Ok(())
}

fn begin_take(state: &mut dispatch::State) -> TestResult<u64> {
    send(state, Input::Speech(SpeechInput::Press))
        .iter()
        .find_map(|effect| {
            if let Effect::SpeechCommand(SpeechEffect::Start { session }) = effect {
                Some(*session)
            } else {
                None
            }
        })
        .ok_or_else(|| "no capture".into())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn every_way_out_of_the_page_stops_the_microphone() -> TestResult {
    let question = Choice::yes_no("RESTART?", Entry::new("YES"), Entry::new("NO"));
    let ways: [(&str, Vec<Input>); 4] = [
        ("back", vec![button(ButtonName::East, ButtonState::Pressed)]),
        ("question", vec![Input::Choice(Box::new(question)), tick()]),
        (
            "menu",
            vec![
                button(ButtonName::Guide, ButtonState::Pressed),
                tick(),
                button(ButtonName::Guide, ButtonState::Released),
                tick(),
            ],
        ),
        ("unplugged pad", vec![Input::Speech(SpeechInput::Disconnected)]),
    ];
    for (way, inputs) in ways {
        let mut state = open()?;
        let session = begin_take(&mut state)?;
        let effects: Vec<Effect> = inputs
            .into_iter()
            .flat_map(|input| send(&mut state, input))
            .collect();
        assert!(
            effects.contains(&Effect::SpeechCommand(SpeechEffect::Stop {
                session,
                transcribe: false
            })),
            "{way} left the microphone on"
        );
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn the_guide_opens_only_on_an_empty_desktop() {
    for (focused, opens) in [(true, false), (false, true)] {
        let mut core = State::with_contexts(Vec::new());
        core.set_window_focused(focused);
        let mut state = dispatch::State::new(core);
        state.start_speech_guide();
        assert_eq!(
            state.settings().test_speech.is_some(),
            opens,
            "an app has focus: {focused}"
        );
    }
}
