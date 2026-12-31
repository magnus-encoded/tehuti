#[cfg(test)]
use core::time::Duration;
#[cfg(test)]
use tehuti_core::{
    State as CoreState,
    dispatch::{Effect, Input, State, step},
    plugin::{RequestKey, SPEECH_BUDGET},
    unit_verbs::{DestinationKind, LauncherRequest},
};
#[cfg(test)]
use tehuti_protocol::{Action, ButtonName, ButtonState, Event, KeyName, Text, parse_context};

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listener {
    Absent,
    Declines,
    Silent,
    Exits,
    Unreachable,
}

#[cfg(test)]
const NOT_TAKING: [Listener; 4] = [
    Listener::Declines,
    Listener::Silent,
    Listener::Exits,
    Listener::Unreachable,
];

#[cfg(test)]
const NOTES: &str = "app_id = 'notes'\n[buttons]\nwest = { quick_info = 'cycle' }\n[speech]\n";

#[cfg(test)]
struct Desktop {
    state: Option<State>,
    listener: Listener,
    requests: u64,
}

#[cfg(test)]
impl Desktop {
    fn new(source: &str, listener: Listener) -> Self {
        let context = parse_context(source).unwrap_or_else(|error| panic!("{source}: {error}"));
        let mut desktop = Self {
            state: Some(State::new(CoreState::with_contexts(vec![context]))),
            listener,
            requests: 0,
        };
        let _focused = desktop.event(Event::Focus {
            app_id: Some("notes".into()),
            title: String::new(),
        });
        desktop
    }

    fn feed(&mut self, first: Input, mut exits: Vec<usize>) -> Vec<Effect> {
        let mut state = self.state.take().unwrap();
        let mut input = first;
        let mut all = Vec::new();
        for _ in 0..64 {
            let (next, effects) = step(state, input);
            state = next;
            input = Input::Resume;
            for effect in effects {
                if let Effect::QueryPlugin(event) = &effect {
                    input = Input::PluginActive(
                        self.listener != Listener::Absent
                            && matches!(event, Event::Speech { .. } | Event::Button { .. }),
                    );
                } else if let Effect::DispatchPlugin { route, .. } = &effect {
                    let reached = *route && self.listener != Listener::Unreachable;
                    if reached {
                        self.requests = self.requests.saturating_add(1);
                    }
                    input = Input::PluginRequest(reached.then(|| (self.key(), Vec::new())));
                } else if effect == Effect::ReadClock {
                    input = Input::ClockRead(Duration::ZERO);
                } else if matches!(effect, Effect::PollSpeech(_)) {
                    input = Input::SpeechPolled(Vec::new());
                } else if effect == Effect::Supervise {
                    input = Input::Supervised(core::mem::take(&mut exits));
                } else {
                    all.push(effect);
                }
            }
            if state.busy() == 0 {
                break;
            }
        }
        assert_eq!(state.busy(), 0, "the dispatcher finished");
        self.state = Some(state);
        all
    }

    const fn key(&self) -> RequestKey {
        RequestKey {
            plugin: 0,
            request_id: self.requests,
        }
    }

    fn event(&mut self, event: Event) -> Vec<Effect> {
        self.feed(
            Input::Event {
                event,
                elapsed: Duration::ZERO,
            },
            Vec::new(),
        )
    }

    fn say(&mut self, phrase: &str) -> Vec<Effect> {
        self.outcome(Event::Speech {
            text: Text::new(phrase.into()).unwrap(),
        })
    }

    fn outcome(&mut self, event: Event) -> Vec<Effect> {
        let mut effects = self.event(event);
        let exits = if self.listener == Listener::Exits {
            vec![0]
        } else {
            Vec::new()
        };
        if self.listener == Listener::Declines {
            effects.extend(self.feed(
                Input::PluginReply {
                    key: self.key(),
                    result: Ok(Vec::new()),
                },
                Vec::new(),
            ));
        }
        let elapsed = if self.listener == Listener::Exits {
            Duration::ZERO
        } else {
            SPEECH_BUDGET
        };
        effects.extend(self.feed(
            Input::Event {
                event: Event::Tick { elapsed },
                elapsed,
            },
            exits,
        ));
        effects.into_iter().filter_map(consequence).collect()
    }
}

#[cfg(test)]
fn consequence(effect: Effect) -> Option<Effect> {
    if let Effect::PluginAction(action) = effect {
        return Some(Effect::Apply(action));
    }
    let bookkeeping = matches!(
        effect,
        Effect::PollSources | Effect::ResetSecretFocus | Effect::SpeechRouted { .. }
    );
    (!bookkeeping).then_some(effect)
}

#[cfg(test)]
fn typed(words: &str) -> Effect {
    Effect::Apply(Action::Text {
        text: Text::new(words.into()).unwrap(),
    })
}

#[cfg(test)]
fn shipped_phrases() -> Vec<String> {
    let mut phrases: Vec<String> = tehuti_core::phrases::command_listing()
        .lines()
        .skip(1)
        .filter_map(|line| line.split('\t').nth(1))
        .flat_map(|cell| cell.split(", "))
        .map(|words| words.trim_end_matches(" (Norwegian)").replace("<name>", "notes"))
        .collect();
    let with_words: Vec<String> = phrases.iter().map(|phrase| format!("{phrase} slash")).collect();
    phrases.extend(with_words);
    phrases.extend(
        [
            "type hello",
            "new notes",
            "scratch that",
            "tab left",
            "zebra quartz",
        ]
        .map(str::to_owned),
    );
    phrases
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn a_declined_type_command_types_its_words() {
    for listener in NOT_TAKING {
        let mut desktop = Desktop::new(NOTES, listener);
        assert_eq!(desktop.say("type hello"), vec![typed("hello ")], "{listener:?}");
        assert_eq!(desktop.say("type slash"), vec![typed("/")], "{listener:?}");
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn a_declined_new_command_opens_the_launcher() {
    for listener in NOT_TAKING {
        let mut desktop = Desktop::new(NOTES, listener);
        let request = LauncherRequest {
            kind: DestinationKind::Creation,
            query: "notes".into(),
        };
        assert_eq!(
            desktop.say("new notes"),
            vec![Effect::OpenLauncher(request)],
            "{listener:?}"
        );
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn a_declined_undo_takes_back_what_the_last_phrase_typed() {
    let backspace = Effect::Apply(Action::Key {
        key: KeyName::Backspace,
        mods: Vec::new(),
    });
    for listener in NOT_TAKING {
        let mut desktop = Desktop::new(NOTES, listener);
        let _typed = desktop.say("type hello");
        assert_eq!(
            desktop.say("scratch that"),
            vec![backspace.clone(); 6],
            "{listener:?}"
        );
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn every_shipped_phrase_survives_a_plugin_that_does_not_take_it() {
    for unmatched in ["", "unmatched_speech = 'type'\n"] {
        let source = NOTES.replacen("[buttons]", &format!("{unmatched}[buttons]"), 1);
        for phrase in shipped_phrases() {
            let expected = Desktop::new(&source, Listener::Absent).say(&phrase);
            for listener in NOT_TAKING {
                let seen = Desktop::new(&source, listener).say(&phrase);
                assert_eq!(seen, expected, "{phrase:?} with {listener:?} and {unmatched:?}");
            }
        }
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn a_declined_button_still_shows_the_next_fact() {
    let press = || Event::Button {
        name: ButtonName::West,
        state: ButtonState::Pressed,
    };
    let expected = Desktop::new(NOTES, Listener::Absent).outcome(press());
    assert!(
        matches!(expected.as_slice(), [Effect::ShowInfo(_)]),
        "{expected:?}"
    );
    for listener in NOT_TAKING {
        let seen = Desktop::new(NOTES, listener).outcome(press());
        assert_eq!(seen, expected, "{listener:?}");
    }
}
