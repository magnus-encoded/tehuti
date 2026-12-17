use tehuti_core::{State, dictation::FieldLines, keyboard::FieldKind, step};
use tehuti_protocol::{Action, Event, Text, parse_context};

fn focused(keyboard: &str) -> Option<State> {
    let context = parse_context(&format!(
        "app_id = 'app'\nunmatched_speech = 'type'\n[buttons]\n[keyboard]\n{keyboard}\n"
    ))
    .ok()?;
    let focus = Event::Focus {
        app_id: Some("app".into()),
        title: String::new(),
    };
    Some(step(State::with_contexts(vec![context]), &focus).0)
}

fn field(
    state: Option<State>,
    kind: FieldKind,
    lines: FieldLines,
    surrounding: Option<(&str, usize)>,
) -> Option<State> {
    let mut state = state?;
    state.set_dictation_field(true, kind);
    state.set_dictation_lines(lines);
    state.set_dictation_surrounding(surrounding.map(|(text, cursor)| (text, cursor, cursor)));
    Some(state)
}

fn typed(state: Option<State>, words: &str) -> Option<String> {
    let speech = Event::Speech {
        text: Text::new(words.into()).ok()?,
    };
    match step(state?, &speech).1.as_slice() {
        [Action::Text { text }] => Some(text.as_str().to_owned()),
        _ => None,
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn dictation_into_an_empty_field_types_no_trailing_space() {
    let state = field(focused(""), FieldKind::Normal, FieldLines::Unknown, Some(("", 0)));
    assert_eq!(typed(state, "photos").as_deref(), Some("photos"));
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn dictation_after_a_word_types_a_leading_space() {
    let before = "Hello there.";
    let state = field(
        focused(""),
        FieldKind::Normal,
        FieldLines::Unknown,
        Some((before, before.len())),
    );
    assert_eq!(typed(state, "How are you?").as_deref(), Some(" How are you?"));
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn dictation_without_surrounding_text_keeps_the_trailing_space() {
    for (keyboard, kind, surrounding) in [
        ("", FieldKind::Normal, None),
        ("", FieldKind::Terminal, Some(("$ ", 2))),
        ("terminal = true", FieldKind::Normal, Some(("$ ", 2))),
    ] {
        let state = field(focused(keyboard), kind, FieldLines::Unknown, surrounding);
        assert_eq!(
            typed(state, "echo hello").as_deref(),
            Some("echo hello "),
            "{keyboard:?} {kind:?} {surrounding:?}"
        );
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn dictation_into_a_known_single_line_field_drops_final_punctuation() {
    for (keyboard, kind, lines) in [
        ("", FieldKind::Url, FieldLines::Unknown),
        ("", FieldKind::Email, FieldLines::Unknown),
        ("", FieldKind::Normal, FieldLines::Single),
        ("single_line = true", FieldKind::Normal, FieldLines::Unknown),
    ] {
        let state = field(focused(keyboard), kind, lines, Some(("", 0)));
        assert_eq!(
            typed(state, "photos.").as_deref(),
            Some("photos"),
            "{keyboard:?} {kind:?} {lines:?}"
        );
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn dictation_into_a_plain_text_field_keeps_final_punctuation() {
    for (keyboard, lines) in [
        ("", FieldLines::Unknown),
        ("single_line = true", FieldLines::Multiple),
    ] {
        let state = field(focused(keyboard), FieldKind::Normal, lines, Some(("", 0)));
        assert_eq!(
            typed(state, "Hello there.").as_deref(),
            Some("Hello there."),
            "{keyboard:?} {lines:?}"
        );
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn unhinted_dictation_without_surrounding_text_obeys_single_line_without_trailing_space() {
    for (keyboard, expected) in [
        ("single_line = true", "photos"),
        ("single_line = false", "photos."),
    ] {
        let state = field(focused(keyboard), FieldKind::Normal, FieldLines::Unhinted, None);
        assert_eq!(typed(state, "photos.").as_deref(), Some(expected), "{keyboard}");
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn multiline_dictation_without_surrounding_text_keeps_punctuation_and_trailing_space() {
    for keyboard in ["single_line = true", "single_line = false"] {
        let state = field(focused(keyboard), FieldKind::Normal, FieldLines::Multiple, None);
        assert_eq!(
            typed(state, "photos.").as_deref(),
            Some("photos. "),
            "{keyboard}"
        );
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the phrase test sits beside the acceptance tests"
)]
fn dictation_of_two_phrases_before_a_surrounding_update_spaces_them() {
    let state = field(focused(""), FieldKind::Normal, FieldLines::Unknown, Some(("", 0)));
    let hello = Event::Speech {
        text: Text::new("hello".into()).unwrap(),
    };
    let state = state.map(|state| step(state, &hello).0);
    assert_eq!(typed(state, "world").as_deref(), Some(" world"));
}

fn undoable() -> Option<State> {
    let context = parse_context(
        "app_id = 'app'\nunmatched_speech = 'type'\n[buttons]\nwest = { undo_dictation = true }\n\
         [speech]\nconfirm = { key = 'enter' }\n",
    )
    .ok()?;
    let focus = Event::Focus {
        app_id: Some("app".into()),
        title: String::new(),
    };
    field(
        Some(step(State::with_contexts(vec![context]), &focus).0),
        FieldKind::Normal,
        FieldLines::Unknown,
        Some(("", 0)),
    )
}

fn after(state: State, event: &Event) -> State {
    step(state, event).0
}

fn speech(words: &str) -> Option<Event> {
    Some(Event::Speech {
        text: Text::new(words.into()).ok()?,
    })
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the phrase test sits beside the acceptance tests"
)]
fn dictation_after_an_undone_phrase_spaces_as_before_it() {
    let hello = speech("hello").unwrap();
    let press = Event::Button {
        name: tehuti_protocol::ButtonName::West,
        state: tehuti_protocol::ButtonState::Pressed,
    };
    let state = after(after(undoable().unwrap(), &hello), &press);
    assert_eq!(typed(Some(state), "world").as_deref(), Some("world"));
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the phrase test sits beside the acceptance tests"
)]
fn dictation_after_a_key_before_a_surrounding_update_keeps_the_trailing_space() {
    let hello = speech("hello").unwrap();
    let confirm = speech("confirm").unwrap();
    let state = after(after(undoable().unwrap(), &hello), &confirm);
    assert_eq!(typed(Some(state), "world").as_deref(), Some("world "));
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the phrase test sits beside the acceptance tests"
)]
fn dictation_after_held_undo_backspaces_keeps_the_trailing_space() {
    let mut state = undoable().unwrap();
    state.set_dictation_surrounding(Some(("Hi", 2, 2)));
    let (state, dictated) = step(state, &speech("hello").unwrap());
    assert!(matches!(dictated.as_slice(), [Action::Text { text }] if text.as_str() == " hello"));
    let press = Event::Button {
        name: tehuti_protocol::ButtonName::West,
        state: tehuti_protocol::ButtonState::Pressed,
    };
    let state = after(state, &press);
    let (state, actions) = step(
        state,
        &Event::Tick {
            elapsed: core::time::Duration::from_secs(2),
        },
    );
    assert!(actions.len() > 1);
    assert!(actions.iter().all(|action| matches!(
        action,
        Action::Key {
            key: tehuti_protocol::KeyName::Backspace,
            mods,
        } if mods.is_empty()
    )));
    assert_eq!(typed(Some(state), "world").as_deref(), Some("world "));
}
