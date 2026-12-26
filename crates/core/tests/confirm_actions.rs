#![cfg(test)]

use core::time::Duration;
use tehuti_core::dispatch::{Effect, Input, State, Sticks, step};
use tehuti_protocol::{Action, ButtonName, ButtonState, Event, KeyName, Text, parse_context};

const PHRASE: &str = "[speech]\n'Delete this mail' = { key = 'delete', confirm = true }";

fn delete() -> Action {
    Action::Key {
        key: KeyName::Delete,
        mods: Vec::new(),
    }
}

#[derive(Default)]
struct Session {
    state: State,
    actions: Vec<Action>,
    plugin: Option<tehuti_core::plugin::RequestKey>,
}

impl Session {
    fn new(mappings: &str) -> Self {
        let context = parse_context(&format!("app_id = 'editor'\n{mappings}")).unwrap();
        let mut session = Self {
            state: State::new(tehuti_core::State::with_contexts(vec![context])),
            ..Self::default()
        };
        session.focus("editor");
        session
    }

    fn send(&mut self, mut input: Input) {
        loop {
            let (next, effects) = step(core::mem::take(&mut self.state), input);
            self.state = next;
            input = Input::Resume;
            for effect in effects {
                if let Effect::Apply(action) | Effect::PluginAction(action) = effect {
                    self.actions.push(action);
                } else if effect == Effect::ReadClock {
                    input = Input::ClockRead(Duration::ZERO);
                } else if matches!(effect, Effect::QueryPlugin(_)) {
                    input = Input::PluginActive(self.plugin.is_some());
                } else if let Effect::DispatchPlugin { route, .. } = effect {
                    input = Input::PluginRequest(self.plugin.filter(|_| route).map(|key| (key, Vec::new())));
                } else if effect == Effect::Supervise {
                    input = Input::Supervised(Vec::new());
                } else if matches!(effect, Effect::ConfirmSecret(_)) {
                    input = Input::SecretConfirmation(false);
                } else if matches!(effect, Effect::PollSpeech(_)) {
                    input = Input::SpeechPolled(Vec::new());
                }
            }
            if self.state.busy() == 0 {
                break;
            }
        }
    }

    fn event(&mut self, event: Event) {
        self.send(Input::Event {
            event,
            elapsed: Duration::ZERO,
        });
    }

    fn focus(&mut self, app: &str) {
        self.event(Event::Focus {
            app_id: Some(app.into()),
            title: String::new(),
        });
    }

    fn say(&mut self, phrase: &str) {
        self.event(Event::Speech {
            text: Text::new(phrase.into()).unwrap(),
        });
    }

    fn tap(&mut self, name: ButtonName) {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            self.event(Event::Button { name, state });
        }
    }

    fn question(&self) -> Option<&str> {
        self.state
            .choice()
            .filter(|open| open.is_open())
            .map(|open| open.choice().question())
    }

    fn asking() -> Self {
        let mut session = Self::new(PHRASE);
        session.say("delete this mail.");
        assert_eq!(session.question(), Some("Delete this mail?"));
        assert!(session.actions.is_empty(), "nothing runs before the answer");
        session
    }
}

#[test]
fn a_phrase_with_confirm_waits_for_the_confirm_button() {
    let mut session = Session::asking();
    session.tap(ButtonName::South);
    assert_eq!(session.question(), None);
    assert_eq!(session.actions, [delete()]);
}

#[test]
fn a_button_with_confirm_needs_a_fresh_press() {
    let mut session = Session::new(
        "[buttons]\nsouth = { key = 'delete', confirm = true }\n[ticker.buttons]\nsouth = 'Discard'",
    );
    for state in [ButtonState::Pressed, ButtonState::Pressed, ButtonState::Released] {
        session.event(Event::Button {
            name: ButtonName::South,
            state,
        });
        assert_eq!(session.question(), Some("Discard?"));
        assert!(session.actions.is_empty(), "the opening press cannot answer");
    }
    session.tap(ButtonName::South);
    assert_eq!(session.actions, [delete()]);
    assert_eq!(session.question(), None);
}

#[test]
fn back_drops_a_confirmed_action() {
    let mut session = Session::asking();
    session.tap(ButtonName::East);
    assert_eq!(session.question(), None);
    assert!(session.actions.is_empty(), "Back cancels");
    session.tap(ButtonName::South);
    assert!(!session.actions.contains(&delete()), "the action is gone");
}

#[test]
fn a_focus_change_drops_a_confirmed_action() {
    let mut session = Session::asking();
    session.focus("viewer");
    assert_eq!(session.question(), None);
    session.tap(ButtonName::South);
    assert!(
        !session.actions.contains(&delete()),
        "the new window gets no Delete"
    );
}

#[test]
fn a_confirm_dialog_closes_after_ten_seconds() {
    let mut session = Session::asking();
    session.send(Input::Tick {
        elapsed: Duration::from_millis(9999),
    });
    assert_eq!(session.question(), Some("Delete this mail?"));
    session.send(Input::Tick {
        elapsed: Duration::from_millis(1),
    });
    assert_eq!(session.question(), None);
    assert!(session.actions.is_empty(), "the clock never accepts");
    session.tap(ButtonName::South);
    assert!(!session.actions.contains(&delete()), "the expired action is gone");
}

#[test]
fn confirm_is_rejected_where_it_has_no_meaning() {
    for (name, mapping) in [
        ("west", "buttons.west = { key = 'delete', confirm = false }"),
        (
            "north",
            "buttons.north = { key = 'delete', hold = true, confirm = true }",
        ),
        ("skip", "speech.skip = { none = true, confirm = true }"),
        ("type", "speech.type = { text_after = true, confirm = true }"),
        (
            "move",
            "speech.move = { layout = 'focus-column-left', confirm = true }",
        ),
        (
            "unlock",
            "speech.unlock = { secret = { entry = 'mail' }, confirm = true }",
        ),
        ("left", "sticks.left.up = { notify = 'hello', confirm = true }"),
    ] {
        let error = parse_context(&format!("app_id = 'editor'\n{mapping}")).unwrap_err();
        assert!(error.contains(name), "{mapping}: {error}");
    }
}

#[test]
fn a_new_phrase_cancels_the_question_and_routes_normally() {
    let mut session = Session::new(&format!("{PHRASE}\nyes = {{ text = 'yes' }}"));
    session.say("delete this mail");
    assert!(session.question().is_some(), "the phrase asks");
    session.say("yes");
    assert_eq!(session.question(), None);
    assert_eq!(
        session.actions,
        [Action::Text {
            text: Text::new("yes".into()).unwrap()
        }]
    );
}

#[test]
fn a_passthrough_dialog_claims_the_pad_until_the_answer() {
    let mut session = Session::new(&format!("[pad]\npassthrough = true\n{PHRASE}"));
    session.say("delete this mail");
    assert!(session.state.overlay_owns_pad(), "the question takes the pad");
    session.tap(ButtonName::South);
    assert_eq!(session.actions, [delete()]);
    assert!(!session.state.overlay_owns_pad(), "the app gets the pad back");
}

#[test]
fn a_stick_asks_once_per_deflection() {
    let mut session = Session::new("[sticks]\nleft.up = { close = 'focused', confirm = true }");
    session.send(Input::Sticks(Sticks {
        left: (0, -1000),
        right: (0, 0),
    }));
    session.send(Input::Tick {
        elapsed: Duration::from_millis(16),
    });
    assert_eq!(session.question(), Some("Close?"));
    assert!(session.actions.is_empty(), "the stick only asks");
    session.tap(ButtonName::South);
    session.send(Input::Tick {
        elapsed: Duration::from_secs(1),
    });
    assert_eq!(session.question(), None);
    assert_eq!(session.actions, [Action::Close]);
}

#[test]
fn a_plugin_fallback_still_asks_before_running_the_mapping() {
    let mut session = Session::new(PHRASE);
    let key = tehuti_core::plugin::RequestKey {
        plugin: 1,
        request_id: 1,
    };
    session.plugin = Some(key);
    session.say("delete this mail");
    assert_eq!(session.question(), None);
    session.send(Input::PluginReply {
        key,
        result: Ok(Vec::new()),
    });
    assert_eq!(session.question(), Some("Delete this mail?"));
    assert!(session.actions.is_empty(), "a fallback cannot skip confirmation");
    session.tap(ButtonName::South);
    assert_eq!(session.actions, [delete()]);
}

#[test]
fn selecting_a_flagged_phrase_in_the_command_list_still_asks() {
    let mut session = Session::new(PHRASE);
    session.say("what can i say");
    session.tap(ButtonName::South);
    assert_eq!(session.question(), Some("Delete this mail?"));
    assert!(session.actions.is_empty(), "selection only asks");
    session.tap(ButtonName::South);
    assert_eq!(session.actions, [delete()]);
}

#[test]
fn confirmed_buttons_show_and_run_the_unlabelled_action() {
    for (mapping, question, expected) in [
        ("restart = true", "Restart?", Action::Restart),
        (
            "launch = 'editor.desktop'",
            "editor?",
            Action::Launch {
                desktop_entry: Text::new("editor.desktop".into()).unwrap(),
            },
        ),
        (
            "text = 'sample'",
            "\"sample\"?",
            Action::Text {
                text: Text::new("sample".into()).unwrap(),
            },
        ),
        (
            "sequence = [{ key = 'delete' }]",
            "Delete?",
            Action::Sequence {
                steps: vec![tehuti_protocol::SequenceStep::Key {
                    key: KeyName::Delete,
                    mods: Vec::new(),
                }]
                .try_into()
                .unwrap(),
            },
        ),
    ] {
        let mut session = Session::new(&format!("[buttons]\nwest = {{ {mapping}, confirm = true }}"));
        session.tap(ButtonName::West);
        assert_eq!(session.question(), Some(question));
        assert!(session.actions.is_empty(), "the first press only asks");
        session.tap(ButtonName::South);
        assert_eq!(session.actions, [expected]);
    }
}
