#![expect(
    clippy::tests_outside_test_module,
    reason = "acceptance checks use exact top-level names"
)]

use core::time::Duration;
use proptest::prelude::*;
use tehuti_core::{
    dispatch::{Effect, Input, State, step},
    speech::SpeechInput,
};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text, parse_context};

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "only dispatch queries need replies during setup"
)]
fn drive(mut state: State, mut input: Input) -> State {
    loop {
        let effects;
        (state, effects) = step(state, input);
        if state.busy() == 0 {
            return state;
        }
        input = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::ReadClock => Some(Input::ClockRead(Duration::ZERO)),
                Effect::QueryPlugin(_) => Some(Input::PluginActive(false)),
                Effect::DispatchPlugin { .. } => Some(Input::PluginRequest(None)),
                Effect::Supervise => Some(Input::Supervised(Vec::new())),
                Effect::ConfirmSecret(_) => Some(Input::SecretConfirmation(false)),
                Effect::SpeechCommand(_) => Some(Input::SpeechSent(true)),
                Effect::PollSpeech(_) => Some(Input::SpeechPolled(Vec::new())),
                _ => None,
            })
            .unwrap_or(Input::Resume);
    }
}

fn open(passthrough: bool, mapping: &str, saved: ButtonName) -> Result<State, String> {
    let source = format!(
        "app_id = 'editor'\n[buttons]\n{mapping} = {{ key = 'enter' }}\n[pad]\npassthrough = {passthrough}"
    );
    let mut state = State::new(tehuti_core::State::with_contexts(vec![parse_context(&source)?]));
    state = drive(state, Input::Controllers(vec!["pad".into()]));
    state = drive(state, Input::ActiveController("pad".into()));
    state = drive(state, Input::ControllerBindings([("pad".into(), saved)].into()));
    state = drive(state, Input::Speech(SpeechInput::Available));
    let event = |event| Input::Event {
        event,
        elapsed: Duration::ZERO,
    };
    state = drive(
        state,
        event(Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        }),
    );
    state = drive(
        state,
        event(Event::Speech {
            text: Text::new("Pop the hood.".into())?,
        }),
    );
    let buttons = [ButtonName::DpadDown, ButtonName::South, ButtonName::DpadDown]
        .into_iter()
        .chain(core::iter::repeat_n(ButtonName::DpadRight, 4))
        .chain([ButtonName::South]);
    for name in buttons {
        for edge in [ButtonState::Pressed, ButtonState::Released] {
            state = drive(state, event(Event::Button { name, state: edge }));
        }
    }
    Ok(state)
}

#[test]
fn listening_for_a_button_runs_nothing() {
    let button = prop_oneof![
        any::<ButtonName>(),
        (0x2c0_u16..=0x2e7).prop_map(ButtonName::PadCode)
    ];
    proptest!(|(
        passthrough in any::<bool>(),
        mapping in prop::sample::select(vec!["west", "north", "south", "start"]),
        saved in prop::sample::select(vec![ButtonName::Start, ButtonName::Record]),
        sequence in prop::collection::vec((button, any::<ButtonState>(), 0_u64..200), 1..100),
    )| {
        let mut state = open(passthrough, mapping, saved).map_err(TestCaseError::fail)?;
        prop_assert_eq!(state.settings().listening_pad(), Some("pad"));
        for (name, edge, millis) in sequence {
            let input = Input::Event { event: Event::Button { name, state: edge }, elapsed: Duration::from_millis(millis) };
            let (next, effects) = step(state, input);
            prop_assert_eq!(next.busy(), 0);
            prop_assert!(effects.iter().all(|effect| matches!(effect, Effect::PersistControllerTalk(..))), "{:?}", effects);
            state = next;
            if state.settings().listening_pad().is_none() {
                break;
            }
        }
    });
}
