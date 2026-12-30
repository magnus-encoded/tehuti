use core::{error::Error, time::Duration};
use proptest::{prelude::*, test_runner::TestRunner};
use tehuti_core::{
    SpeechContext, SpeechPreview, State,
    dispatch::{self, Effect, Input},
    preview_speech, step, verbs,
};
use tehuti_protocol::{Action, Event, Text, Verb, parse_context};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Desktop {
    state: State,
    verbs: Vec<Verb>,
}

impl SpeechContext for Desktop {
    fn speech_state(&self) -> dispatch::State {
        dispatch::State::new(self.state.clone())
    }

    fn speech_plugin(&self, event: &Event) -> Option<String> {
        let Event::Speech { text } = event else {
            return None;
        };
        verbs::route([(0, self.verbs.as_slice())], text.as_str()).map(|_| "notes".into())
    }
}

fn route(desktop: &Desktop, event: Event) -> Result<&'static str, TestCaseError> {
    let mut state = dispatch::State::new(desktop.state.clone());
    let mut input = Input::Event {
        event,
        elapsed: Duration::ZERO,
    };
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
                    return Ok("plugin");
                }
                input = Input::PluginRequest(None);
            } else if let Effect::Apply(action) = effect {
                if matches!(&action, Action::Notice { text } if text.as_str() == "NO SPEECH MAPPING") {
                    return Ok("nothing");
                }
                return Ok(if matches!(action, Action::Text { .. }) {
                    "types"
                } else {
                    "runs"
                });
            } else if matches!(
                effect,
                Effect::OpenLauncher(_) | Effect::Playback(_) | Effect::ShowInfo(_)
            ) {
                return Ok("runs");
            }
        }
        if state.busy() == 0 {
            return Ok(if state.settings().open || state.keyboard().is_open() {
                "runs"
            } else {
                "nothing"
            });
        }
    }
    Err(TestCaseError::fail("dispatch did not finish"))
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
    );
    TestRunner::deterministic()
        .run(&strategy, |(phrase, focused, dictate, fuzzy, text, plugin)| {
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
            let desktop = Desktop { state, verbs };
            let preview = match preview_speech(&desktop, phrase) {
                SpeechPreview::Runs(_) => "runs",
                SpeechPreview::Types => "types",
                SpeechPreview::Plugin(_) => "plugin",
                SpeechPreview::Nothing => "nothing",
            };
            let event = Event::Speech {
                text: Text::new(phrase.into()).map_err(TestCaseError::fail)?,
            };
            prop_assert_eq!(preview, route(&desktop, event)?);
            Ok(())
        })
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn preview_changes_no_state() {
    let mut desktop = Desktop {
        state: State::default(),
        verbs: vec!["recordnote".into(), "invoke".into()],
    };
    desktop
        .state
        .set_plugin_invoke_words(0, vec!["usage-report".into()]);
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
