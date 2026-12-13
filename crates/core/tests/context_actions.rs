//! Context action routing across generated button and phrase mappings.

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use tehuti_core::unit_verbs::reserved_word;

fn context_action_phrase_from(words: impl Strategy<Value = String>) -> impl Strategy<Value = String> {
    words.prop_filter("the core takes reserved words before any context", |phrase| {
        reserved_word(phrase).is_none()
    })
}

fn context_action_phrase() -> impl Strategy<Value = String> {
    context_action_phrase_from("[a-z]{1,20}")
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn context_action_phrases_never_include_a_reserved_word() {
    for word in ["new", "configure", "konfigurer"] {
        let mut runner = TestRunner::deterministic();
        assert!(
            context_action_phrase_from(Just(word.to_owned()))
                .new_tree(&mut runner)
                .is_err(),
            "{word}"
        );
    }
    let mut runner = TestRunner::deterministic();
    let strategy = context_action_phrase();
    for _ in 0..10_000 {
        let phrase = strategy.new_tree(&mut runner).unwrap().current();
        assert_eq!(reserved_word(&phrase), None, "{phrase}");
    }
}

#[cfg(test)]
mod context_actions {
    use proptest::prelude::*;
    use tehuti_core::{State, step};
    use tehuti_protocol::{Action, ButtonName, ButtonState, Event, Text, parse_context};

    proptest! {
        #[test]
        fn phrases_and_buttons_route_application_actions(
            app_id in "[a-z]{1,20}", phrase in super::context_action_phrase(), value in any::<Text>(),
            kind in 0_u8..3,
            button in prop_oneof![Just(ButtonName::East), Just(ButtonName::West), Just(ButtonName::North)],
        ) {
            let (field, mapped, expected) = match kind {
                0 => ("launch", value.as_str(), Action::Launch { desktop_entry: value.clone() }),
                1 => ("close", "focused", Action::Close),
                _ => ("notify", value.as_str(), Action::Notice { text: value.clone() }),
            };
            let mapping = toml::Value::Table(toml::Table::from_iter([
                (field.into(), toml::Value::String(mapped.into())),
            ]));
            let button_name = toml::Value::try_from(button).unwrap().as_str().unwrap().to_owned();
            let source = toml::Table::from_iter([
                ("app_id".into(), toml::Value::String(app_id.clone())),
                ("buttons".into(), toml::Value::Table(toml::Table::from_iter([(button_name, mapping.clone())]))),
                ("speech".into(), toml::Value::Table(toml::Table::from_iter([(phrase.clone(), mapping)]))),
            ]).to_string();
            let context = parse_context(&source).unwrap();
            prop_assert!(context.key_for(button).is_none());
            prop_assert!(tehuti_core::plugin::validate_actions(vec![expected.clone()], &[
                tehuti_protocol::Permission::Key, tehuti_protocol::Permission::Text,
                tehuti_protocol::Permission::Quit,
            ]).is_err(), "application actions remain core-only");
            let (state, _) = step(State::with_contexts(vec![context]), &Event::Focus { app_id: Some(app_id), title: String::new() });
            for event in [Event::Button { name: button, state: ButtonState::Pressed }, Event::Speech { text: Text::new(phrase).unwrap() }] {
                let (_, actions) = step(state.clone(), &event);
                prop_assert_eq!(actions, vec![expected.clone()]);
            }
        }
    }
}
