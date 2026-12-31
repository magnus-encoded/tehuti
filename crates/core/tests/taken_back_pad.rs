#![cfg(test)]

use core::time::Duration;
use tehuti_core::{
    command_overlay::Group,
    dispatch::{Effect, Input, State, step},
    pad::PadFamily,
};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text, parse_context};

fn send(state: State, event: Event) -> State {
    let (mut state, mut effects) = step(
        state,
        Input::Event {
            event,
            elapsed: Duration::ZERO,
        },
    );
    while state.busy() > 0 {
        let reply = match effects.last() {
            Some(Effect::ReadClock) => Input::ClockRead(Duration::ZERO),
            Some(Effect::QueryPlugin(_)) => Input::PluginActive(false),
            Some(Effect::DispatchPlugin { .. }) => Input::PluginRequest(None),
            Some(Effect::Supervise) => Input::Supervised(Vec::new()),
            Some(Effect::SpeechCommand(_)) => Input::SpeechSent(true),
            Some(Effect::PollSpeech(_)) => Input::SpeechPolled(Vec::new()),
            Some(Effect::InvalidReply) => panic!("unexpected dispatch reply"),
            Some(_) | None => Input::Resume,
        };
        (state, effects) = step(state, reply);
    }
    state
}

fn focus(state: State, app: &str) -> State {
    send(
        state,
        Event::Focus {
            app_id: Some(app.into()),
            title: String::new(),
        },
    )
}

fn passthrough(pad: PadFamily) -> State {
    let global =
        parse_context("app_id = '*'\n[ticker]\nenabled = true\n[buttons]\neast = { key = 'escape' }")
            .unwrap();
    let first = parse_context(concat!(
        "app_id = 'first'\n[pad]\npassthrough = true\n",
        "[buttons]\nwest = { key = 'r' }\n",
        "[sticks]\nleft.up = { key = 'z' }\n",
    ))
    .unwrap();
    let second = parse_context("app_id = 'second'\n[pad]\npassthrough = true").unwrap();
    let mut core = tehuti_core::State::with_contexts(vec![global, first, second]);
    core.set_pad_family(pad);
    focus(State::new(core), "first")
}

fn button(state: State, name: ButtonName, phase: ButtonState) -> State {
    send(state, Event::Button { name, state: phase })
}

fn hold_view(state: State) -> State {
    let state = button(state, ButtonName::Select, ButtonState::Pressed);
    let state = send(
        state,
        Event::Tick {
            elapsed: Duration::from_millis(500),
        },
    );
    button(state, ButtonName::Select, ButtonState::Released)
}

fn ticker(state: &State) -> Vec<String> {
    state
        .core()
        .bar()
        .ticker()
        .unwrap()
        .entries
        .iter()
        .map(|entry| entry.text(|_| true))
        .collect()
}

#[test]
fn ticker_follows_a_taken_back_pad() {
    for (pad, hint) in [
        (PadFamily::Letters, "Hold View -> app"),
        (PadFamily::Symbols, "Hold Share -> app"),
        (PadFamily::Nintendo, "Hold − -> app"),
    ] {
        let state = passthrough(pad);
        let original = ticker(&state);
        assert_eq!(original[0], "Pad -> app");
        let state = hold_view(state);
        let taken = ticker(&state);
        assert_eq!(taken[0], hint);
        assert!(!taken.iter().any(|entry| entry == "Pad -> app"));
        assert!(taken.iter().any(|entry| entry == "L↑ -> [Z]"));
        assert_eq!(ticker(&hold_view(state)), original);
    }
}

#[test]
fn ticker_restores_pad_owner_on_focus_change() {
    let state = hold_view(passthrough(PadFamily::Letters));
    assert_eq!(ticker(&state)[0], "Hold View -> app");
    let state = focus(state, "second");
    assert_eq!(ticker(&state)[0], "Pad -> app");
}

#[test]
fn disconnect_restores_the_passthrough_ticker() {
    let state = hold_view(passthrough(PadFamily::Letters));
    assert_eq!(ticker(&state)[0], "Hold View -> app");
    let (state, _) = step(state, Input::ControllerDisconnected);
    assert_eq!(ticker(&state)[0], "Pad -> app");
}

fn tap_guide(state: State) -> State {
    let state = button(state, ButtonName::Guide, ButtonState::Pressed);
    button(state, ButtonName::Guide, ButtonState::Released)
}

#[test]
fn ticker_follows_a_guide_tap_between_the_levels() {
    for app in ["first", "plain"] {
        let state = focus(passthrough(PadFamily::Letters), app);
        let at_app_level = ticker(&state);
        let state = tap_guide(state);
        let at_columns_level = ticker(&state);
        assert_eq!(state.core().level(), tehuti_core::Level::Columns);
        assert_ne!(at_columns_level, at_app_level, "{app}");
        assert!(!at_columns_level.iter().any(|entry| entry == "Pad -> app"));
        assert_eq!(
            at_columns_level,
            ticker(&focus(state.clone(), app)),
            "{app}: the hints of the columns level"
        );
        assert_eq!(ticker(&tap_guide(state)), at_app_level, "{app}");
    }
}

fn commands(state: State) -> (State, Vec<Group>) {
    let state = send(
        state,
        Event::Speech {
            text: Text::new("what can i say".into()).unwrap(),
        },
    );
    let groups = state.command_overlay().unwrap().groups().to_vec();
    let state = button(state, ButtonName::East, ButtonState::Pressed);
    let state = button(state, ButtonName::East, ButtonState::Released);
    (state, groups)
}

#[test]
fn command_overlay_follows_a_taken_back_pad() {
    let (state, original) = commands(passthrough(PadFamily::Letters));
    assert_eq!(original[0].items, Vec::new());
    let (state, taken) = commands(hold_view(state));
    for (group, pad, result) in [
        (0, "X", "[R]"),
        (0, "L↑", "[Z]"),
        (1, "A", "[⏎]"),
        (1, "B", "[Esc]"),
        (1, "Y", "Keyboard"),
    ] {
        assert!(
            taken[group]
                .items
                .iter()
                .any(|item| item.pad_text().as_deref() == Some(pad) && item.result_text() == result),
            "missing {pad} -> {result}"
        );
    }
    let (_, restored) = commands(hold_view(state));
    assert_eq!(restored, original);
}

fn menu_over_a_game() -> State {
    let state = focus(passthrough(PadFamily::Letters), "first");
    let state = button(state, ButtonName::Guide, ButtonState::Pressed);
    let state = send(
        state,
        Event::Tick {
            elapsed: Duration::from_millis(500),
        },
    );
    button(state, ButtonName::Guide, ButtonState::Released)
}

#[test]
fn the_system_menu_takes_the_pad_from_a_game() {
    let state = menu_over_a_game();
    assert!(state.core().menu().is_some());
    assert!(state.overlay_owns_pad(), "the open menu");
    let state = button(state, ButtonName::East, ButtonState::Pressed);
    assert!(state.core().menu().is_none());
    assert!(
        state.overlay_owns_pad(),
        "the button that closed the menu is still down"
    );
    let state = button(state, ButtonName::East, ButtonState::Released);
    assert!(!state.overlay_owns_pad(), "the game has the pad again");
}

#[test]
fn settings_from_the_system_menu_take_the_pad_from_a_game() {
    let mut state = menu_over_a_game();
    let on_settings = |shown: &State| {
        let menu = shown.core().menu().unwrap();
        menu.text()
            .lines()
            .any(|line| line.starts_with('>') && line.contains("SETTINGS"))
    };
    for _ in 0..20 {
        if on_settings(&state) {
            break;
        }
        state = button(state, ButtonName::DpadDown, ButtonState::Pressed);
        state = button(state, ButtonName::DpadDown, ButtonState::Released);
    }
    assert!(on_settings(&state), "{}", state.core().menu().unwrap().text());
    state = button(state, ButtonName::South, ButtonState::Pressed);
    state = button(state, ButtonName::South, ButtonState::Released);
    assert!(state.settings().open);
    assert!(state.overlay_owns_pad(), "the settings have the pad");
    state = button(state, ButtonName::East, ButtonState::Pressed);
    state = button(state, ButtonName::East, ButtonState::Released);
    assert!(!state.settings().open);
    assert!(!state.overlay_owns_pad(), "the game has the pad again");
}
