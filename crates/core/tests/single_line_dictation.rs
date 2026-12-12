//! Unmatched speech typed into the focused text field, shaped by the field's line hint and terminal marking.

#![cfg(test)]

use core::time::Duration;
use tehuti_core::{
    dispatch::{Effect, Input, State, step},
    keyboard::FieldKind,
};
use tehuti_protocol::{Action, Event, Text, parse_context};

fn run(mut state: State, initial: Input) -> (State, Vec<Effect>) {
    let mut input = initial;
    let mut trace = Vec::new();
    for _ in 0..64 {
        let (next, effects) = step(state, input);
        state = next;
        input = Input::Resume;
        for effect in effects {
            if let Effect::QueryPlugin(_) = effect {
                input = Input::PluginActive(false);
            } else if let Effect::DispatchPlugin { .. } = effect {
                input = Input::PluginRequest(None);
            } else if let Effect::ConfirmSecret(_) = effect {
                input = Input::SecretConfirmation(false);
            } else if let Effect::PollSpeech(_) = effect {
                input = Input::SpeechPolled(Vec::new());
            } else if let Effect::SpeechCommand(_) = effect {
                input = Input::SpeechSent(true);
            } else if effect == Effect::ReadClock {
                input = Input::ClockRead(Duration::ZERO);
            } else if effect == Effect::Supervise {
                input = Input::Supervised(Vec::new());
            }
            trace.push(effect);
        }
        if state.busy() == 0 {
            break;
        }
    }
    (state, trace)
}

fn event(event: Event) -> Input {
    Input::Event {
        event,
        elapsed: Duration::ZERO,
    }
}

fn focused(context: &str) -> State {
    let context = parse_context(&format!("app_id = 'files'\nunmatched_speech = 'type'\n{context}")).unwrap();
    run(
        State::new(tehuti_core::State::with_contexts(vec![context])),
        event(Event::Focus {
            app_id: Some("files".into()),
            title: String::new(),
        }),
    )
    .0
}

fn field(state: State, kind: FieldKind, multiline: bool) -> State {
    run(
        state,
        Input::TextField {
            active: true,
            changed: true,
            kind,
            multiline,
        },
    )
    .0
}

fn typed(state: State, phrase: &str) -> Vec<String> {
    run(
        state,
        event(Event::Speech {
            text: Text::new(phrase.into()).unwrap(),
        }),
    )
    .1
    .into_iter()
    .filter_map(|effect| {
        if let Effect::Apply(Action::Text { text }) = effect {
            Some(text.as_str().to_owned())
        } else {
            None
        }
    })
    .collect()
}

#[test]
fn dictation_into_a_single_line_field_drops_the_trailing_space_and_final_punctuation() {
    let state = field(focused("[buttons]"), FieldKind::Normal, false);
    assert_eq!(typed(state.clone(), "photos."), vec!["photos"]);
    assert_eq!(typed(state.clone(), " Where is it?"), vec!["Where is it"]);
    assert_eq!(typed(state.clone(), "Wait, what. "), vec!["Wait, what"]);
    assert_eq!(typed(state, "..."), Vec::<String>::new());
    let url = field(focused("[buttons]"), FieldKind::Url, false);
    assert_eq!(typed(url, "example.org."), vec!["example.org"]);
}

#[test]
fn dictation_into_a_multiline_field_keeps_the_trailing_space() {
    let state = field(focused("[buttons]"), FieldKind::Normal, true);
    assert_eq!(typed(state.clone(), "photos."), vec!["photos. "]);
    assert_eq!(typed(state, "and more"), vec!["and more "]);
}

#[test]
fn dictation_into_a_terminal_keeps_the_trailing_space_and_punctuation() {
    let field_kind = field(focused("[buttons]"), FieldKind::Terminal, false);
    assert_eq!(typed(field_kind, "echo hello."), vec!["echo hello. "]);
    let marked = field(
        focused("[buttons]\n[keyboard]\nterminal = true"),
        FieldKind::Normal,
        false,
    );
    assert_eq!(typed(marked, "echo hello."), vec!["echo hello. "]);
}

#[test]
fn dictation_without_an_active_text_field_keeps_the_trailing_space() {
    assert_eq!(typed(focused("[buttons]"), "photos."), vec!["photos. "]);
    let left = run(
        field(focused("[buttons]"), FieldKind::Normal, false),
        Input::TextField {
            active: false,
            changed: false,
            kind: FieldKind::Normal,
            multiline: false,
        },
    )
    .0;
    assert_eq!(typed(left, "photos."), vec!["photos. "]);
}

#[test]
fn mapped_phrases_in_a_single_line_field_type_their_own_text() {
    let state = field(
        focused("[buttons]\n[speech]\n'home' = { text = 'home. ' }"),
        FieldKind::Normal,
        false,
    );
    assert_eq!(typed(state, "home"), vec!["home. "]);
}

#[test]
fn a_mapping_that_types_its_phrase_and_a_space_keeps_the_space_in_a_single_line_field() {
    let state = field(
        focused("[buttons]\n[speech]\n'photos' = { text = 'photos ' }"),
        FieldKind::Normal,
        false,
    );
    assert_eq!(typed(state, "photos"), vec!["photos "]);
}
