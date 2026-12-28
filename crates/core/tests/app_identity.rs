#![cfg(test)]

use tehuti_core::{AppIdentity, State, step};
use tehuti_protocol::{Action, ButtonName, ButtonState, Event, KeyName, Text, parse_context};

#[test]
fn an_app_identity_ignores_the_desktop_ending() {
    let bare = AppIdentity::new("org.example.App");
    let entry = AppIdentity::new("org.example.App.desktop");
    assert_eq!(entry.as_written(), "org.example.App.desktop");
    assert!(bare.matches(entry));
    assert!(entry.matches(bare));
    assert!(entry.matches(entry));
    for name in [
        "org.example.app",
        "org.example.App.Beta",
        "org.example.App.desktop.desktop",
    ] {
        let other = AppIdentity::new(name);
        assert!(!bare.matches(other), "{name}");
        assert!(!entry.matches(other), "{name}");
    }
}

#[test]
fn an_empty_or_global_name_matches_no_application() {
    for name in ["", "*", ".desktop", "*.desktop"] {
        let invalid = AppIdentity::new(name);
        for candidate in ["", "*", ".desktop", "*.desktop", "org.example.App"] {
            let other = AppIdentity::new(candidate);
            assert!(!invalid.matches(other), "{name:?} and {candidate:?}");
            assert!(!other.matches(invalid), "{candidate:?} and {name:?}");
        }
    }
}

#[test]
fn a_context_with_a_desktop_ending_reaches_its_window() {
    let context = parse_context(
        "app_id = 'org.example.App.desktop'\n[buttons]\neast = { key = 'tab' }\n[speech]\nconfirm = { key = 'enter' }",
    ).unwrap();
    assert_eq!(context.app_id(), "org.example.App.desktop");
    let global = parse_context("app_id = '*'\n[buttons]\nwest = { key = 'space' }").unwrap();
    let (focused, _) = step(
        State::with_contexts(vec![global, context]),
        &Event::Focus {
            app_id: Some("org.example.App".into()),
            title: String::new(),
        },
    );
    let press = |name| Event::Button {
        name,
        state: ButtonState::Pressed,
    };
    let key = |key| Action::Key {
        key,
        mods: Vec::new(),
    };
    let (focused, button) = step(focused, &press(ButtonName::East));
    assert_eq!(button, [key(KeyName::Tab)]);
    let (focused, phrase) = step(
        focused,
        &Event::Speech {
            text: Text::new("confirm".into()).unwrap(),
        },
    );
    assert_eq!(phrase, [key(KeyName::Enter)]);
    let (_, inherited) = step(focused, &press(ButtonName::West));
    assert_eq!(inherited, [key(KeyName::Space)]);
}
