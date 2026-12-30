use core::{error::Error, time::Duration};
use proptest::{prelude::*, test_runner::TestRunner};
use tehuti_core::{
    SpeechContext, SpeechPreview, State,
    dispatch::{self, Effect, Input},
    preview_speech, step, verbs,
};
use tehuti_protocol::{Action, ButtonName, ButtonState, Event, Text, Verb, parse_context};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Desktop {
    state: dispatch::State,
    verbs: Vec<Verb>,
}

impl SpeechContext for Desktop {
    fn speech_state(&self) -> dispatch::State {
        self.state.clone()
    }

    fn speech_plugin(&self, event: &Event) -> Option<String> {
        let Event::Speech { text } = event else {
            return None;
        };
        verbs::route([(0, self.verbs.as_slice())], text.as_str()).map(|_| "notes".into())
    }
}

#[derive(Debug, Clone, Copy)]
enum Start {
    Application,
    Menu,
    Settings,
    Keyboard,
    Password,
}

fn speech(phrase: &str) -> Result<Input, TestCaseError> {
    Ok(Input::Event {
        event: Event::Speech {
            text: Text::new(phrase.into()).map_err(TestCaseError::fail)?,
        },
        elapsed: Duration::ZERO,
    })
}

struct Routed {
    state: dispatch::State,
    effects: Vec<Effect>,
    plugin: bool,
}

fn settle(desktop: &Desktop, mut input: Input) -> Result<Routed, TestCaseError> {
    let mut state = desktop.state.clone();
    let mut seen = Vec::new();
    for _turn in 0..32 {
        let effects;
        (state, effects) = dispatch::step(state, input);
        input = Input::Resume;
        for effect in effects {
            if effect == Effect::Supervise {
                input = Input::Supervised(Vec::new());
            } else if matches!(effect, Effect::PollSpeech(_)) {
                input = Input::SpeechPolled(Vec::new());
            } else if let Effect::QueryPlugin(query) = effect {
                input = Input::PluginActive(desktop.speech_plugin(&query).is_some());
            } else if let Effect::DispatchPlugin { route, .. } = effect {
                if route {
                    return Ok(Routed {
                        state,
                        effects: seen,
                        plugin: true,
                    });
                }
                input = Input::PluginRequest(None);
            } else {
                seen.push(effect);
            }
        }
        if state.busy() == 0 {
            return Ok(Routed {
                state,
                effects: seen,
                plugin: false,
            });
        }
    }
    Err(TestCaseError::fail("dispatch did not finish"))
}

fn started(mut desktop: Desktop, start: Start) -> Result<Desktop, TestCaseError> {
    let inputs = match start {
        Start::Application => Vec::new(),
        Start::Menu => [
            Event::Button {
                name: ButtonName::Guide,
                state: ButtonState::Pressed,
            },
            Event::Button {
                name: ButtonName::Guide,
                state: ButtonState::Released,
            },
            Event::Tick {
                elapsed: Duration::from_secs(1),
            },
        ]
        .map(|event| Input::Event {
            event,
            elapsed: Duration::from_secs(1),
        })
        .to_vec(),
        Start::Settings => vec![speech("settings")?],
        Start::Keyboard => vec![speech("keyboard")?],
        Start::Password => vec![Input::TextField {
            active: true,
            changed: true,
            kind: tehuti_core::keyboard::FieldKind::Password,
        }],
    };
    for input in inputs {
        desktop.state = settle(&desktop, input)?.state;
    }
    let opened = match start {
        Start::Application => true,
        Start::Menu => desktop.state.core().menu().is_some(),
        Start::Settings => desktop.state.settings().open,
        Start::Keyboard => desktop.state.keyboard().is_open(),
        Start::Password => desktop.state.keyboard().password_field_active(),
    };
    prop_assert!(opened, "{start:?} did not open");
    Ok(desktop)
}

fn views(state: &dispatch::State) -> [bool; 3] {
    [
        state.core().menu().is_some(),
        state.settings().open,
        state.keyboard().is_open(),
    ]
}

fn route(desktop: &Desktop, phrase: &str) -> Result<&'static str, TestCaseError> {
    let routed = settle(desktop, speech(phrase)?)?;
    if routed.plugin {
        return Ok("plugin");
    }
    if views(&routed.state) != views(&desktop.state) {
        return Ok("runs");
    }
    let changed = routed.effects.iter().find(|effect| {
        !matches!(
            effect,
            Effect::SpeechRouted { .. }
                | Effect::PollSources
                | Effect::PasswordSpeechIgnored
                | Effect::Apply(Action::Notice { .. })
        )
    });
    Ok(match changed {
        Some(Effect::Apply(Action::Text { .. })) => "types",
        Some(_) => "runs",
        None if routed.state.keyboard() != desktop.state.keyboard() => "types",
        None => "nothing",
    })
}

fn phrases() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "jump ahead",
        "Jump ahead!",
        "jump ahed",
        "open notes",
        "ordinary words",
        "copy",
        "play",
        "settings",
        "keyboard",
        "invoke notes",
        "type notes",
        "press enter",
        "recordnote today",
    ])
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn preview_matches_what_routing_does() -> Result<(), Box<dyn Error>> {
    let strategy = (
        phrases(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        prop::sample::select(vec![
            Start::Application,
            Start::Menu,
            Start::Settings,
            Start::Keyboard,
            Start::Password,
        ]),
    );
    TestRunner::deterministic()
        .run(
            &strategy,
            |(phrase, focused, dictate, fuzzy, text, plugin, start)| {
                let app = if focused { "editor" } else { "*" };
                let option = if dictate { "unmatched_speech = 'type'" } else { "" };
                let mapping = if text { "text = 'jump'" } else { "key = 'enter'" };
                let context = parse_context(&format!(
                    "app_id = '{app}'\n{option}\n[buttons]\n[speech]\n'jump ahead' = {{ {mapping} }}\n\
            'recordnote today' = {{ key = 'tab' }}\n[speech_matching]\nfuzzy = {fuzzy}"
                ))
                .map_err(TestCaseError::fail)?;
                let (mut state, _) = step(
                    State::with_contexts(vec![context]),
                    &Event::Focus {
                        app_id: Some("editor".into()),
                        title: String::new(),
                    },
                );
                state.set_window_focused(true);
                let verbs = if plugin {
                    vec!["recordnote".into(), "invoke".into(), "type".into()]
                } else {
                    Vec::new()
                };
                let desktop = started(
                    Desktop {
                        state: dispatch::State::new(state),
                        verbs,
                    },
                    start,
                )?;
                let preview = match preview_speech(&desktop, phrase) {
                    SpeechPreview::Runs(_) => "runs",
                    SpeechPreview::Types => "types",
                    SpeechPreview::Plugin(_) => "plugin",
                    SpeechPreview::Nothing => "nothing",
                };
                prop_assert_eq!(
                    preview,
                    route(&desktop, phrase)?,
                    "{:?} {:?} {:?}",
                    start,
                    phrase,
                    settle(&desktop, speech(phrase)?)?.effects
                );
                Ok(())
            },
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn preview_changes_no_state() {
    let mut core = State::default();
    core.set_plugin_invoke_words(0, vec!["usage-report".into()]);
    let desktop = Desktop {
        state: dispatch::State::new(core),
        verbs: vec!["recordnote".into(), "invoke".into()],
    };
    let before = desktop.clone();
    assert_eq!(
        preview_speech(&desktop, "recordnote today"),
        SpeechPreview::Plugin("notes".into()),
        "only the owner is returned"
    );
    assert_eq!(
        preview_speech(&desktop, "invoke usage report"),
        SpeechPreview::Types,
        "invoke takes priority over a plugin verb"
    );
    assert!(
        matches!(preview_speech(&desktop, "pop the hood"), SpeechPreview::Runs(_)),
        "settings opens"
    );
    assert_eq!(desktop, before, "preview can only read verb definitions");
}
