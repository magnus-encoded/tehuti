#![cfg(test)]

use core::time::Duration;
use tehuti_core::dispatch::{Effect, Input, State, step};
use tehuti_protocol::{Event, Text};

#[test]
fn capture_phrases_reach_no_context() {
    for phrase in [
        "screenshot",
        "screenshot window",
        "start recording",
        "stop recording",
    ] {
        assert!(!tehuti_core::phrase_reaches_contexts(phrase), "{phrase}");
    }
    let context = tehuti_protocol::parse_context(
        "app_id = '*'\n[buttons]\n[speech.screenshot]\nnotify = 'context took it'",
    )
    .unwrap();
    let effects = spoken_effects(
        State::new(tehuti_core::State::with_contexts(vec![context])),
        "Screenshot",
    );
    assert!(effects.contains(&Effect::RunMenuCommand(tehuti_core::menu::Command::Screenshot)));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Apply(tehuti_protocol::Action::Notice { .. })))
    );
}

#[test]
fn dictating_screenshot_types_it_rather_than_capturing() {
    let (state, _) = spoken(State::default(), "keyboard");
    assert!(state.keyboard().is_open());
    for phrase in ["Screenshot.", "screenshot window"] {
        let (dictated, effects) = spoken(state.clone(), phrase);
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::RunMenuCommand(_))),
            "{phrase}: {effects:?}"
        );
        assert!(dictated.keyboard().draft().contains("creenshot"), "{phrase}");
    }
}

fn spoken_effects(state: State, phrase: &str) -> Vec<Effect> {
    spoken(state, phrase).1
}

fn spoken(mut state: State, phrase: &str) -> (State, Vec<Effect>) {
    let mut input = Input::Event {
        event: Event::Speech {
            text: Text::new(phrase.into()).unwrap(),
        },
        elapsed: Duration::ZERO,
    };
    let mut effects = Vec::new();
    for _ in 0..32 {
        let (next, stepped) = step(state, input);
        state = next;
        input = Input::Resume;
        for effect in stepped {
            if matches!(effect, Effect::QueryPlugin(_)) {
                input = Input::PluginActive(true);
            } else if matches!(effect, Effect::DispatchPlugin { .. }) {
                input = Input::PluginRequest(None);
            } else if effect == Effect::ReadClock {
                input = Input::ClockRead(Duration::ZERO);
            } else if matches!(effect, Effect::PollSpeech(_)) {
                input = Input::SpeechPolled(vec![]);
            } else if effect == Effect::Supervise {
                input = Input::Supervised(vec![]);
            }
            effects.push(effect);
        }
        if state.busy() == 0 {
            break;
        }
    }
    (state, effects)
}
