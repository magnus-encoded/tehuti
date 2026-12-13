//! Unmatched speech typed into a text field: docs/contexts.md#dictation

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn dictation_into_an_empty_field_types_no_trailing_space() {
    let state = field("", Field::NORMAL, Some(("", 0))).unwrap();
    assert_eq!(typed(state, "photos"), ["photos"]);
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn dictation_after_a_word_types_a_leading_space() {
    let state = field("", Field::NORMAL, Some(("Hello there.", 12))).unwrap();
    assert_eq!(typed(state, "How are you?"), [" How are you?"]);
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn dictation_without_surrounding_text_keeps_the_trailing_space() {
    let unreported = field("", Field::NORMAL, None).unwrap();
    assert_eq!(typed(unreported, "echo hello"), ["echo hello "]);
    let terminal = field("", Field::TERMINAL, Some(("$ ", 2))).unwrap();
    assert_eq!(typed(terminal, "echo hello"), ["echo hello "]);
    let marked = field("[keyboard]\nterminal = true", Field::NORMAL, Some(("$ ", 2))).unwrap();
    assert_eq!(typed(marked, "echo hello"), ["echo hello "]);
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn dictation_into_a_known_single_line_field_drops_final_punctuation() {
    for (context, kind) in [
        ("", Field::URL),
        ("", Field::EMAIL),
        ("[keyboard]\nsingle_line = true", Field::NORMAL),
    ] {
        let state = field(context, kind, Some(("", 0))).unwrap();
        assert_eq!(typed(state, "photos."), ["photos"], "{context} {kind:?}");
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn dictation_into_a_plain_text_field_keeps_final_punctuation() {
    let state = field("", Field::NORMAL, Some(("", 0))).unwrap();
    assert_eq!(typed(state, "Hello there."), ["Hello there."]);
}

#[cfg(test)]
mod dictation_spacing {
    use super::{Field, field, typed};

    #[test]
    fn a_multiline_field_keeps_final_punctuation_whatever_the_context_says() {
        let state = field("[keyboard]\nsingle_line = true", Field::MULTILINE, Some(("", 0))).unwrap();
        assert_eq!(typed(state, "Hello there."), ["Hello there."]);
    }

    #[test]
    fn a_terminal_keeps_final_punctuation_even_when_marked_single_line() {
        let state = field(
            "[keyboard]\nsingle_line = true\nterminal = true",
            Field::NORMAL,
            Some(("", 0)),
        )
        .unwrap();
        assert_eq!(typed(state, "git status."), ["git status. "]);
    }

    #[test]
    fn a_cursor_after_a_space_types_no_leading_space() {
        let state = field("", Field::NORMAL, Some(("Hello ", 6))).unwrap();
        assert_eq!(typed(state, "there"), ["there"]);
    }
}

use core::time::Duration;

use tehuti_core::{
    dispatch::{Effect, Input, State, step},
    keyboard::{FieldKind, FieldLines},
};
use tehuti_protocol::{Action, Event, Text, parse_context};

#[derive(Debug, Clone, Copy)]
struct Field {
    kind: FieldKind,
    lines: FieldLines,
}

impl Field {
    const NORMAL: Self = Self {
        kind: FieldKind::Normal,
        lines: FieldLines::Unknown,
    };
    const MULTILINE: Self = Self {
        kind: FieldKind::Normal,
        lines: FieldLines::Multi,
    };
    const URL: Self = Self {
        kind: FieldKind::Url,
        lines: FieldLines::Single,
    };
    const EMAIL: Self = Self {
        kind: FieldKind::Email,
        lines: FieldLines::Single,
    };
    const TERMINAL: Self = Self {
        kind: FieldKind::Terminal,
        lines: FieldLines::Unknown,
    };
}

const fn reply_for(effect: &Effect) -> Option<Input> {
    if matches!(effect, Effect::ReadClock) {
        return Some(Input::ClockRead(Duration::ZERO));
    }
    if matches!(effect, Effect::QueryPlugin(_)) {
        return Some(Input::PluginActive(false));
    }
    if matches!(effect, Effect::DispatchPlugin { .. }) {
        return Some(Input::PluginRequest(None));
    }
    if matches!(effect, Effect::Supervise) {
        return Some(Input::Supervised(Vec::new()));
    }
    if matches!(effect, Effect::ConfirmSecret(_)) {
        return Some(Input::SecretConfirmation(false));
    }
    if matches!(effect, Effect::SpeechCommand(_)) {
        return Some(Input::SpeechSent(true));
    }
    if matches!(effect, Effect::PollSpeech(_)) {
        return Some(Input::SpeechPolled(Vec::new()));
    }
    None
}

fn run(initial: State, input: Input) -> (State, Vec<Effect>) {
    let mut trace = Vec::new();
    let (mut state, mut effects) = step(initial, input);
    while !effects.is_empty() || state.busy() > 0 {
        let mut reply = None;
        for effect in effects {
            reply = reply_for(&effect);
            trace.push(effect);
            if reply.is_some() {
                break;
            }
        }
        if state.busy() == 0 {
            break;
        }
        (state, effects) = step(state, reply.unwrap_or(Input::Resume));
    }
    (state, trace)
}

const fn event(event: Event) -> Input {
    Input::Event {
        event,
        elapsed: Duration::ZERO,
    }
}

fn field(keyboard: &str, field: Field, surrounding: Option<(&str, usize)>) -> Option<State> {
    let context = parse_context(&format!(
        "app_id = 'files'\nunmatched_speech = 'type'\n{keyboard}"
    ))
    .ok()?;
    let state = State::new(tehuti_core::State::with_contexts(vec![context]));
    let (state, _) = run(
        state,
        event(Event::Focus {
            app_id: Some("files".into()),
            title: String::new(),
        }),
    );
    let (mut state, _) = run(
        state,
        Input::TextField {
            active: true,
            changed: true,
            kind: field.kind,
            lines: field.lines,
        },
    );
    state.set_keyboard_surrounding(surrounding.map(|(text, cursor)| (text.to_owned(), cursor, cursor)));
    Some(state)
}

fn typed(state: State, phrase: &str) -> Vec<String> {
    let Ok(spoken) = Text::new(phrase.into()) else {
        return Vec::new();
    };
    let (_, effects) = run(state, event(Event::Speech { text: spoken }));
    effects
        .iter()
        .filter_map(|effect| {
            if let Effect::Apply(Action::Text { text }) = effect {
                Some(text.as_str().to_owned())
            } else {
                None
            }
        })
        .collect()
}
