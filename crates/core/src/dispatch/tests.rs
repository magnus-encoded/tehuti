use core::fmt::Write as _;

use super::*;
use crate::Said;
use proptest::prelude::*;
use tehuti_protocol::{KeyName, Text};

/// Scripted answers to query effects, standing in for the compositor.
#[derive(Default)]
struct World {
    plugin_active: bool,
    wallpaper_save_fails: bool,
    secret_consumes: bool,
    speech_output: VecDeque<Vec<SpeechInput>>,
    exits: VecDeque<Vec<usize>>,
    trace: Vec<Effect>,
    clock: VecDeque<Duration>,
    request: Option<(RequestKey, Vec<Permission>)>,
    close_focus: Option<Event>,
    /// When set, the world answers each launcher request with a launcher over these rows.
    destinations: Option<Vec<crate::launcher::Destination>>,
}

impl World {
    fn run(&mut self, state: State, input: Input) -> State {
        let depth = state.busy();
        self.run_at_depth(state, input, depth)
    }

    fn close_focus(&mut self, state: State) -> State {
        if let Some(event) = self.close_focus.take() {
            self.run(
                state,
                Input::Event {
                    event,
                    elapsed: Duration::from_secs(9),
                },
            )
        } else {
            state
        }
    }

    fn event(&mut self, state: State, event: Event) -> State {
        self.run(
            state,
            Input::Event {
                event,
                elapsed: Duration::ZERO,
            },
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the harness answers every dispatch effect in one table"
    )]
    fn run_at_depth(&mut self, state: State, input: Input, depth: usize) -> State {
        let (mut state, mut effects) = step(state, input);
        loop {
            let mut reply = Input::Resume;
            for effect in effects {
                self.trace.push(effect.clone());
                match effect {
                    Effect::ReadClock => {
                        reply = Input::ClockRead(self.clock.pop_front().unwrap_or(Duration::from_millis(16)));
                    }
                    Effect::InvalidReply => panic!("valid world replies"),
                    Effect::QueryPlugin(_) => reply = Input::PluginActive(self.plugin_active),
                    Effect::DispatchPlugin { route, .. } => {
                        reply = Input::PluginRequest(if route { self.request.clone() } else { None });
                    }
                    Effect::Supervise => {
                        reply = Input::Supervised(self.exits.pop_front().unwrap_or_default());
                    }
                    Effect::ConfirmSecret(_) => reply = Input::SecretConfirmation(self.secret_consumes),
                    Effect::SpeechCommand(_) => reply = Input::SpeechSent(true),
                    Effect::PollSpeech(_) => {
                        reply = Input::SpeechPolled(self.speech_output.pop_front().unwrap_or_default());
                    }
                    Effect::Handle(event) => state = self.event(state, event),
                    Effect::Apply(Action::Close) | Effect::PluginAction(Action::Close) => {
                        state = self.close_focus(state);
                    }
                    Effect::WallpaperSave(index) if !self.wallpaper_save_fails => {
                        state = self.run(state, Input::WallpaperSaved(index));
                    }
                    Effect::OpenLauncher(request) if self.destinations.is_some() => {
                        let rows = self.destinations.clone().unwrap_or_default();
                        let launcher = crate::launcher::Launcher::new(&request.query, rows, Some(1000));
                        state = self.run(state, Input::Launcher(Box::new(launcher)));
                    }
                    Effect::ChooseLauncher(_)
                    | Effect::LauncherUsed(_)
                    | Effect::OpenLauncher(_)
                    | Effect::ConfigureCurrentContext { .. }
                    | Effect::AdjusterValue { .. }
                    | Effect::ReadVolume
                    | Effect::ReadBrightness
                    | Effect::ReadWindowSize(_)
                    | Effect::SetWindowSize { .. }
                    | Effect::LayoutCommand(_)
                    | Effect::ZoomRepeat(_)
                    | Effect::SetVolume(_)
                    | Effect::SetMute(_)
                    | Effect::ToggleMute
                    | Effect::SetMicrophoneMute(_)
                    | Effect::ToggleMicrophoneMute
                    | Effect::ListAudioOutputs
                    | Effect::SelectAudioOutputId(_)
                    | Effect::SelectAudioOutput(_)
                    | Effect::SetBrightness(_)
                    | Effect::SettingsMode(_)
                    | Effect::PersistMode(_)
                    | Effect::SettingsBarFont(_)
                    | Effect::SettingsBarCorner(_)
                    | Effect::SetUpdateChannel(_)
                    | Effect::SettingsModalityLog(_)
                    | Effect::SettingsScale(_)
                    | Effect::WallpaperPreview(_)
                    | Effect::WallpaperSave(_)
                    | Effect::UnlockWallpapers
                    | Effect::SettingsController(_)
                    | Effect::PersistControllerTalk(_, _)
                    | Effect::PersistControllerDeadzone(_, _)
                    | Effect::RecentreController(_)
                    | Effect::PersistController(_)
                    | Effect::SettingsMicrophone(_)
                    | Effect::SettingsSpeechEngine(_)
                    | Effect::SettingsSpeechLocation(_)
                    | Effect::SettingsControllerEnabled { .. }
                    | Effect::SettingsMicrophoneEnabled { .. }
                    | Effect::ListMicrophones
                    | Effect::ListRemoteHosts
                    | Effect::ConnectRemoteMicrophone { .. }
                    | Effect::RunMenuCommand(_)
                    | Effect::ShowInfo(_)
                    | Effect::Playback(_)
                    | Effect::DismissInfo
                    | Effect::RetrySpeech
                    | Effect::PasswordSpeechIgnored
                    | Effect::FocusGapExpired
                    | Effect::MovePointer { .. }
                    | Effect::Scroll { .. }
                    | Effect::Click { .. }
                    | Effect::MouseMode(_)
                    | Effect::PollSources
                    | Effect::Chord(_)
                    | Effect::ConfirmPressed(_)
                    | Effect::ResetSecretFocus
                    | Effect::Apply(_)
                    | Effect::PluginAction(_)
                    | Effect::PluginRejected(_)
                    | Effect::SpeechFailed { .. }
                    | Effect::TranscriptReceived { .. }
                    | Effect::GuideChord { .. }
                    | Effect::SpeechRouted { .. }
                    | Effect::SaveDestination { .. }
                    | Effect::ApplyUpdate
                    | Effect::ApplyRollback
                    | Effect::RestartIntoUpdate
                    | Effect::UpdateNotice(_)
                    | Effect::Desktop(_) => {}
                }
            }
            if state.busy() <= depth {
                return state;
            }
            (state, effects) = step(state, reply);
        }
    }
}

fn focus(app_id: &str) -> Event {
    Event::Focus {
        app_id: Some(app_id.into()),
        title: String::new(),
    }
}

fn position(trace: &[Effect], wanted: impl Fn(&Effect) -> bool) -> usize {
    trace.iter().position(wanted).expect("effect present")
}

#[test]
fn focus_cancels_pending_transcript_before_polling_elapsed_time() {
    let mut world = World::default();
    let mut state = State::default();
    for input in [SpeechInput::Available, SpeechInput::Press, SpeechInput::Release] {
        state = world.run(state, Input::Speech(input));
    }
    world.speech_output.push_back(vec![SpeechInput::Transcript {
        session: 0,
        text: Text::new("stale".into()).unwrap(),
    }]);
    world.trace.clear();
    state = world.run(
        state,
        Input::Event {
            event: focus("other"),
            elapsed: Duration::from_millis(5),
        },
    );
    assert_eq!(state.busy(), 0);
    assert!(world.trace.contains(&Effect::TranscriptReceived {
        session: 0,
        text: Text::new("stale".into()).unwrap(),
        admitted: false,
        number: None,
    }));
    assert!(!world.trace.iter().any(|effect| matches!(
        effect,
        Effect::Handle(_) | Effect::SpeechFailed { .. } | Effect::Apply(_)
    )));
}

#[test]
fn focus_routes_before_its_tick_and_cancels_capture_first() {
    let mut world = World::default();
    let mut state = State::default();
    for input in [SpeechInput::Available, SpeechInput::Press] {
        state = world.run(state, Input::Speech(input));
    }
    world.trace.clear();
    let _state = world.run(
        state,
        Input::Event {
            event: focus("other"),
            elapsed: Duration::ZERO,
        },
    );
    let trace = &world.trace;
    let reset = position(trace, |effect| *effect == Effect::ResetSecretFocus);
    let cancel = position(trace, |effect| {
        matches!(
            effect,
            Effect::SpeechCommand(SpeechEffect::Stop {
                transcribe: false,
                ..
            })
        )
    });
    let route = position(trace, |effect| {
        matches!(effect, Effect::QueryPlugin(Event::Focus { .. }))
    });
    let tick = position(trace, |effect| {
        matches!(effect, Effect::QueryPlugin(Event::Tick { .. }))
    });
    let poll = position(trace, |effect| matches!(effect, Effect::PollSpeech(_)));
    assert_eq!(trace.first(), Some(&Effect::Supervise));
    assert!(reset < cancel && cancel < route && route < tick && tick < poll);
}

fn event_is(event: &Event, button: ButtonName) -> bool {
    matches!(event, Event::Button { name, .. } if *name == button)
}

fn arbitrary_button() -> impl Strategy<Value = Event> {
    (
        prop::sample::select(vec![
            ButtonName::South,
            ButtonName::East,
            ButtonName::Record,
            ButtonName::Guide,
            ButtonName::Start,
        ]),
        prop::bool::ANY,
    )
        .prop_map(|(name, pressed)| Event::Button {
            name,
            state: if pressed {
                ButtonState::Pressed
            } else {
                ButtonState::Released
            },
        })
}

fn arbitrary_event() -> impl Strategy<Value = Event> {
    prop_oneof![
        arbitrary_button(),
        "[a-z]{1,8}".prop_map(|text| Event::Speech {
            text: Text::new(text).unwrap()
        }),
        "[a-z]{1,4}".prop_map(|app| focus(&app)),
        (0_u64..4000).prop_map(|millis| Event::Tick {
            elapsed: Duration::from_millis(millis)
        }),
    ]
}

proptest! {
    #[test]
    fn every_event_finishes_its_frame(
        events in prop::collection::vec(arbitrary_event(), 0..40),
        contexts in arbitrary_contexts(),
        plugin_active in prop::bool::ANY,
        secret_consumes in prop::bool::ANY,
    ) {
        let mut world = World { plugin_active, secret_consumes, ..World::default() };
        let app = contexts[0].app_id().to_owned();
        let mut state = configured(contexts, &app);
        for event in events {
            state = world.run(state, Input::Event { event, elapsed: Duration::from_millis(16) });
            prop_assert_eq!(state.busy(), 0);
        }
    }

    #[test]
    fn input_events_tick_before_they_route(event in arbitrary_button(), secret_consumes in prop::bool::ANY, contexts in arbitrary_contexts()) {
        let mut world = World { secret_consumes, ..World::default() };
        let app = contexts[0].app_id().to_owned();
        let _state = world.run(configured(contexts, &app), Input::Event { event: event.clone(), elapsed: Duration::ZERO });
        let trace = &world.trace;
        let ticked_first = matches!(trace.first(), Some(Effect::QueryPlugin(Event::Tick { .. })));
        prop_assert!(ticked_first);
        let poll = position(trace, |effect| *effect == Effect::PollSources);
        let routed = trace.iter().position(|effect| *effect == Effect::QueryPlugin(event.clone()));
        let supervisions: Vec<_> = trace.iter().enumerate().filter_map(|(index, effect)| (*effect == Effect::Supervise).then_some(index)).collect();
        prop_assert_eq!(supervisions.len(), 2);
        prop_assert!(supervisions[0] < poll && poll < supervisions[1]);
        let record = event_is(&event, ButtonName::Record);
        let south = event_is(&event, ButtonName::South);
        if record || event_is(&event, ButtonName::Guide) || (south && secret_consumes) {
            prop_assert!(routed.is_none());
        } else {
            prop_assert!(routed.is_some_and(|routed| supervisions[1] < routed));
        }
        if south {
            let pressed = position(trace, |effect| matches!(effect, Effect::ConfirmPressed(_)));
            let confirm = position(trace, |effect| matches!(effect, Effect::ConfirmSecret(_)));
            prop_assert!(supervisions[1] < pressed && pressed < confirm);
        }
    }

    #[test]
    fn without_plugins_dispatch_applies_what_the_step_returns(
        contexts in arbitrary_contexts(),
        events in prop::collection::vec(arbitrary_event(), 0..40),
    ) {
        let (applied, expected) = dispatch_and_step(contexts, events);
        prop_assert_eq!(applied, expected);
    }
}

/// Runs `events` through dispatch and through `crate::step`, returning the actions each applied.
fn dispatch_and_step(
    contexts: Vec<tehuti_protocol::Context>,
    events: Vec<Event>,
) -> (Vec<Action>, Vec<Action>) {
    let mut world = World::default();
    let app = contexts[0].app_id().to_owned();
    let mut reference = crate::step(crate::State::with_contexts(contexts), &focus(&app)).0;
    let mut state = State::new(reference.clone());
    let mut expected = Vec::new();
    for event in events {
        let record = event_is(&event, ButtonName::Record);
        if !matches!(event, Event::Tick { .. } | Event::Focus { .. }) {
            let (next, mut actions) = crate::step(
                reference,
                &Event::Tick {
                    elapsed: Duration::from_millis(16),
                },
            );
            reference = next;
            expected.append(&mut actions);
        }
        // Dispatch opens the launcher for an unmapped "new <words>" phrase and never steps core.
        let consumed = matches!(&event, Event::Speech { text }
            if crate::unit_verbs::new_request(text.as_str()).is_some() && !reference.context_maps_speech(text.as_str()))
            || (!matches!(event, Event::Tick { .. } | Event::Focus { .. })
                && !event_is(&event, ButtonName::Guide)
                && !event_is(&event, ButtonName::Start)
                && !matches!(&event, Event::Button { name, state: ButtonState::Released } if reference.in_chord(*name))
                && state.choice().is_some_and(crate::choice::Open::is_open));
        if !record && !consumed {
            let (next, mut actions) = crate::step(reference, &event);
            reference = next;
            expected.append(&mut actions);
        }
        if let Event::Focus { .. } = event {
            let (next, mut actions) = crate::step(
                reference,
                &Event::Tick {
                    elapsed: Duration::from_millis(16),
                },
            );
            reference = next;
            expected.append(&mut actions);
        }
        state = world.run(
            state,
            Input::Event {
                event,
                elapsed: Duration::from_millis(16),
            },
        );
    }
    let applied: Vec<Action> = world
        .trace
        .into_iter()
        .filter_map(|effect| {
            if let Effect::Apply(action) = effect {
                Some(action)
            } else {
                None
            }
        })
        .collect();
    (applied, expected)
}

fn press(name: ButtonName) -> Event {
    Event::Button {
        name,
        state: ButtonState::Pressed,
    }
}

fn release(name: ButtonName) -> Event {
    Event::Button {
        name,
        state: ButtonState::Released,
    }
}

fn plain_context() -> Vec<tehuti_protocol::Context> {
    vec![tehuti_protocol::parse_context("app_id = 'a'\n[buttons]\n[speech]\n").unwrap()]
}

#[test]
fn speech_after_capture_choice_and_guide_hold_applies_the_steps_notice() {
    let contexts = vec![tehuti_protocol::parse_context("app_id = 'a'\npush_to_talk = ['record']\n").unwrap()];
    let events = vec![
        press(ButtonName::Guide),
        release(ButtonName::Guide),
        press(ButtonName::South),
        press(ButtonName::Start),
        press(ButtonName::South),
        press(ButtonName::Guide),
        Event::Tick {
            elapsed: Duration::from_millis(484),
        },
        Event::Speech {
            text: Text::new("a".into()).unwrap(),
        },
    ];
    let mut fresh_pick = events.clone();
    fresh_pick.insert(3, release(ButtonName::South));
    let (applied, expected) = dispatch_and_step(contexts.clone(), events);
    assert_eq!(applied, expected);
    let (fresh_applied, fresh_expected) = dispatch_and_step(contexts, fresh_pick);
    assert_eq!(
        fresh_expected,
        vec![Action::Notice {
            text: Text::new("NO SPEECH MAPPING".into()).unwrap()
        }]
    );
    assert_eq!(fresh_applied, fresh_expected);
}

#[test]
fn a_capture_choice_leaves_a_mapped_start_press_to_the_step() {
    let contexts =
        vec![tehuti_protocol::parse_context("app_id = 'a'\n[buttons]\nstart = { key = 'enter' }\n").unwrap()];
    let (applied, expected) = dispatch_and_step(
        contexts,
        vec![
            press(ButtonName::Guide),
            release(ButtonName::Guide),
            press(ButtonName::South),
            press(ButtonName::Start),
        ],
    );
    assert_eq!(applied, expected);
}

#[test]
fn a_choice_consuming_a_chord_release_leaves_the_next_press_to_the_step() {
    let (applied, expected) = dispatch_and_step(
        plain_context(),
        vec![
            press(ButtonName::Guide),
            press(ButtonName::South),
            press(ButtonName::South),
            release(ButtonName::South),
            release(ButtonName::Guide),
            press(ButtonName::South),
        ],
    );
    assert_eq!(applied, expected);

    assert_eq!(
        applied,
        vec![Action::Key {
            key: KeyName::Enter,
            mods: Vec::new()
        }]
    );
}

#[test]
fn a_held_guide_chord_cannot_also_close_the_system_menu() {
    let (applied, expected) = dispatch_and_step(
        plain_context(),
        vec![
            press(ButtonName::Guide),
            release(ButtonName::East),
            release(ButtonName::South),
            press(ButtonName::East),
            release(ButtonName::Guide),
            press(ButtonName::Guide),
            Event::Tick {
                elapsed: Duration::from_millis(484),
            },
            press(ButtonName::East),
            Event::Speech {
                text: Text::new("a".into()).unwrap(),
            },
        ],
    );
    assert_eq!(applied, expected);
}

#[test]
fn a_start_held_through_a_choice_prevents_the_guide_menu_until_released() {
    let mut world = World::default();
    let mut state = configured(plain_context(), "a");
    state = world.run(
        state,
        Input::Choice(Box::new(crate::choice::Choice::yes_no(
            "Continue?",
            crate::choice::Entry::new("Yes"),
            crate::choice::Entry::new("No"),
        ))),
    );
    state = world.event(state, press(ButtonName::Start));
    state = world.event(state, press(ButtonName::Guide));
    state = world.event(
        state,
        Event::Tick {
            elapsed: Duration::from_millis(500),
        },
    );
    assert!(state.core().menu().is_none());
    state = world.event(state, release(ButtonName::Guide));
    state = world.event(state, release(ButtonName::Start));
    state = world.event(state, press(ButtonName::Guide));
    state = world.event(
        state,
        Event::Tick {
            elapsed: Duration::from_millis(500),
        },
    );
    assert!(state.core().menu().is_some());
}

#[test]
fn a_record_press_inside_the_guide_window_leaves_a_later_face_button_to_the_step() {
    let events = vec![
        press(ButtonName::Guide),
        release(ButtonName::Guide),
        press(ButtonName::Record),
        press(ButtonName::South),
    ];
    let (applied, expected) = dispatch_and_step(plain_context(), events);
    assert_eq!(applied, expected);
}

#[test]
fn a_start_press_during_the_guide_hold_leaves_a_later_face_button_to_the_step() {
    let events = vec![
        press(ButtonName::Guide),
        press(ButtonName::Start),
        release(ButtonName::Guide),
        press(ButtonName::South),
    ];
    let (applied, expected) = dispatch_and_step(plain_context(), events);
    assert_eq!(applied, expected);
}

#[test]
fn a_failed_speech_command_marks_speech_unavailable() {
    let mut state = State::default();
    let mut world = World::default();
    state = world.run(state, Input::Speech(SpeechInput::Available));
    let (state, started) = step(state, Input::Speech(SpeechInput::Press));
    assert!(matches!(
        started.as_slice(),
        [Effect::SpeechCommand(SpeechEffect::Start { .. })]
    ));
    let (state, stopped) = step(state, Input::SpeechSent(false));
    assert!(matches!(
        stopped.as_slice(),
        [Effect::SpeechCommand(SpeechEffect::Stop {
            transcribe: false,
            ..
        })]
    ));
    let (state, finished) = step(state, Input::SpeechSent(true));
    assert_eq!(finished, Vec::new());
    assert_eq!(state.busy(), 0);
    world.trace.clear();
    let _state = world.run(state, Input::Speech(SpeechInput::Press));
    assert_eq!(world.trace, Vec::new());
}

fn arbitrary_mapping() -> impl Strategy<Value = String> {
    prop_oneof![
        prop::sample::select(vec![
            "{ key = 'enter' }",
            "{ key = 'tab' }",
            "{ close = 'focused' }"
        ])
        .prop_map(str::to_owned),
        (
            prop::sample::select(vec!["text", "notify", "launch"]),
            "[a-z]{1,12}"
        )
            .prop_map(|(kind, text)| format!("{{ {kind} = '{text}' }}")),
    ]
}

fn arbitrary_contexts() -> impl Strategy<Value = Vec<tehuti_protocol::Context>> {
    let button_mappings = prop::collection::hash_map(
        prop::sample::select(vec!["east", "west", "north", "south", "guide", "start"]),
        arbitrary_mapping(),
        0..6,
    );
    let speech_mappings = prop::collection::hash_map("[a-z]{1,8}", arbitrary_mapping(), 0..6);
    prop::collection::vec(
        ("[a-z]{1,8}", button_mappings, speech_mappings, prop::bool::ANY),
        1..5,
    )
    .prop_map(|entries| {
        entries
            .into_iter()
            .map(|(app, buttons, speech, unmatched)| {
                let mut source = format!(
                    "app_id = '{app}'\n{}[buttons]\n",
                    if unmatched {
                        "unmatched_speech = 'type'\n"
                    } else {
                        ""
                    }
                );
                for (button, mapping) in buttons {
                    writeln!(source, "{button} = {mapping}").unwrap();
                }
                source.push_str("[speech]\n");
                for (phrase, mapping) in speech {
                    writeln!(source, "'{phrase}' = {mapping}").unwrap();
                }
                tehuti_protocol::parse_context(&source).unwrap()
            })
            .collect()
    })
}

fn configured(contexts: Vec<tehuti_protocol::Context>, app: &str) -> State {
    let core = crate::State::with_contexts(contexts);
    State::new(crate::step(core, &focus(app)).0)
}

proptest! {
    #[test]
    fn plugin_dispatch_precedes_fallback_and_requests_defer_it(
        mut contexts in arbitrary_contexts(),
        text in "[a-z]{1,12}",
        plugin in 0_usize..8,
        accepted in prop::bool::ANY,
        focusing in prop::bool::ANY,
    ) {
        let app = String::from("dispatch-test");
        let event = Event::Speech { text: Text::new("dispatch".into()).unwrap() };
        let fallback = Action::Text { text: Text::new(text.clone()).unwrap() };
        contexts.insert(0, tehuti_protocol::parse_context(&format!("app_id = '{app}'\n[buttons]\n[speech]\ndispatch = {{ text = {} }}", toml::Value::String(text))).unwrap());
        let key = RequestKey { plugin, request_id: 1 };
        let mut world = World { plugin_active: true,
            request: accepted.then_some((key, vec![Permission::Text])), ..World::default() };
        let mut initial = configured(contexts, &app);
        let event = if focusing {
            let (core, _, _) = crate::plugin::step(initial.core().clone(), crate::plugin::Input::Request {
                key, event, permissions: vec![Permission::Text],
            });
            initial = State::new(core);
            focus("other")
        } else { event };
        let mut state = world.run(initial, Input::Event { event: event.clone(), elapsed: Duration::ZERO });
        let dispatch = position(&world.trace, |effect| matches!(effect, Effect::DispatchPlugin { event: sent, route } if *sent == event && *route != focusing));
        let applied = world.trace.iter().position(|effect| *effect == Effect::Apply(fallback.clone()));
        if accepted && !focusing {
            prop_assert!(applied.is_none());
            prop_assert_eq!(state.core().pending_decisions(), 1);
            world.trace.clear();
            state = world.run(state, Input::PluginReply { key, result: Ok(vec![]) });
            prop_assert_eq!(&without_routing(&world.trace), &vec![Effect::PluginAction(fallback)]);
            let ran = settled(&world.trace);
            prop_assert!(ran.len() == 1 && matches!(ran[0].1, preview::SpeechOutcome::Ran(_)), "the fallback settles the take once as a command that ran: {:?}", ran);
            prop_assert_eq!(state.core().pending_decisions(), 0);
        } else {
            prop_assert!(applied.is_some_and(|index| dispatch < index));
            prop_assert_eq!(state.core().pending_decisions(), 0);
        }
    }

    #[test]
    fn close_nested_focus_finishes_before_outer_focus_samples_clock(
        mut contexts in arbitrary_contexts(),
        nested_elapsed in 1_u64..100,
        outer_elapsed in 100_u64..200,
        marker in "[a-z]{1,12}",
        plugin in 0_usize..8,
    ) {
        let app = String::from("dispatch-test");
        let marker_action = Action::Text { text: Text::new(marker.clone()).unwrap() };
        contexts.insert(0, tehuti_protocol::parse_context(&format!("app_id = '{app}'\n[buttons.east]\ntext = {}\n[speech]\nclose = {{ close = 'focused' }}", toml::Value::String(marker))).unwrap());
        let initial = configured(contexts, &app);
        let (core, _, _) = crate::plugin::step(initial.core().clone(), crate::plugin::Input::Request {
            key: RequestKey { plugin, request_id: 1 },
            event: Event::Speech { text: Text::new("close".into()).unwrap() }, permissions: vec![],
        });
        let mut world = World { close_focus: Some(focus(&app)), clock: [Duration::from_millis(nested_elapsed), Duration::from_millis(outer_elapsed)].into(), ..World::default() };
        let state = world.run(State::new(core), Input::Event { event: focus("outer"), elapsed: Duration::from_secs(9) });
        prop_assert_eq!(state.busy(), 0);
        let close = position(&world.trace, |effect| *effect == Effect::Apply(Action::Close));
        let nested = position(&world.trace, |effect| *effect == Effect::QueryPlugin(focus(&app)));
        let clocks: Vec<_> = world.trace.iter().enumerate().filter_map(|(index, effect)| (*effect == Effect::ReadClock).then_some(index)).collect();
        prop_assert_eq!(clocks.len(), 2);
        prop_assert!(close < nested && nested < clocks[0] && clocks[0] < clocks[1]);
        let ticks: Vec<_> = world.trace.iter().filter_map(|effect| if let Effect::QueryPlugin(Event::Tick { elapsed }) = effect { Some(*elapsed) } else { None }).collect();
        prop_assert_eq!(ticks, vec![Duration::from_millis(nested_elapsed), Duration::from_millis(outer_elapsed)]);
        world.trace.clear();
        let _state = world.run(state, Input::Event { event: Event::Button { name: ButtonName::East, state: ButtonState::Pressed }, elapsed: Duration::ZERO });
        prop_assert!(world.trace.contains(&Effect::Apply(marker_action)));
    }
}

#[test]
fn missing_or_mismatched_reply_aborts_only_the_waiting_frame() {
    for reply in [
        Input::Resume,
        Input::Supervised(vec![]),
        Input::ClockRead(Duration::ZERO),
    ] {
        let (outer, _) = step(
            State::default(),
            Input::Event {
                event: focus("outer"),
                elapsed: Duration::ZERO,
            },
        );
        let (nested, _) = step(
            outer,
            Input::Tick {
                elapsed: Duration::ZERO,
            },
        );
        let (mut state, effects) = step(nested, reply);
        assert_eq!(effects, vec![Effect::InvalidReply]);
        assert_eq!(state.busy(), 1);
        (state, _) = step(state, Input::Supervised(vec![]));
        let mut world = World::default();
        state = world.run_at_depth(state, Input::Resume, 0);
        assert_eq!(state.busy(), 0);
        for _ in 0..3 {
            let (next, resumed) = step(state, Input::Resume);
            assert_eq!(resumed, vec![]);
            assert_eq!(next.busy(), 0);
            state = next;
        }
    }
}

#[test]
fn voice_bar_follows_capture_routing_and_expiry_through_dispatch() {
    let mut world = World::default();
    let mut state = world.run(State::default(), Input::Speech(SpeechInput::Available));
    state = world.run(state, Input::Speech(SpeechInput::Press));
    assert_eq!(state.core().bar().segments()[1].text, "Listening…");
    let preview = Text::new("hello".into()).unwrap();
    world.trace.clear();
    state = world.run(
        state,
        Input::Speech(SpeechInput::Interim {
            session: 0,
            text: preview.clone(),
        }),
    );
    assert_eq!(state.core().bar().segments()[1].text, "hello");
    assert!(world.trace.is_empty(), "previews stay in core");
    state = world.run(
        state,
        Input::Tick {
            elapsed: SHORTEST_TAKE,
        },
    );
    state = world.run(state, Input::Speech(SpeechInput::Release));
    assert_eq!(state.core().bar().segments()[1].text, "Transcribing…");
    state = world.run(
        state,
        Input::Speech(SpeechInput::Transcript {
            session: 0,
            text: preview,
        }),
    );
    assert_eq!(state.core().bar().segments()[1].text, "No speech mapping");
    state = world.run(
        state,
        Input::Tick {
            elapsed: crate::bar::RESULT_LIFETIME,
        },
    );
    assert_eq!(state.core().bar().segments().len(), 1, "focused context chip");
}

#[test]
fn focus_clears_voice_bar_and_rejects_old_capture_through_dispatch() {
    let mut world = World::default();
    let mut state = world.run(State::default(), Input::Speech(SpeechInput::Available));
    state = world.run(state, Input::Speech(SpeechInput::Press));
    state = world.run(
        state,
        Input::Event {
            event: focus("new"),
            elapsed: Duration::ZERO,
        },
    );
    state = world.run(
        state,
        Input::Speech(SpeechInput::Interim {
            session: 0,
            text: Text::new("stale".into()).unwrap(),
        }),
    );
    assert_eq!(
        state.core().bar().segments(),
        vec![crate::bar::Segment {
            text: "new".into(),
            tone: crate::bar::Tone::Context,
        }]
    );
}

fn configured_mouse(contexts: Vec<tehuti_protocol::Context>) -> State {
    let app = contexts[0].app_id().to_owned();
    configured(contexts, &app)
}

fn pad_button(name: ButtonName, state: ButtonState) -> Input {
    Input::Event {
        event: Event::Button { name, state },
        elapsed: Duration::ZERO,
    }
}

fn held_long_enough_to_talk(name: ButtonName, state: ButtonState) -> Input {
    Input::Event {
        event: Event::Button { name, state },
        elapsed: SHORTEST_TAKE,
    }
}

fn finish_view_double_tap(world: &mut World, state: State) -> State {
    let state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
    world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed))
}

proptest! {
    #[test]
    fn single_view_presses_keep_the_mapping_without_toggling(
        mut contexts in arbitrary_contexts(),
        duration in 0_u64..10000,
        key in prop::sample::select(vec!["tab", "space", "escape"]),
    ) {
        contexts.insert(0, tehuti_protocol::parse_context(&format!("app_id = 'mouse-test'\n[buttons.select]\nkey = '{key}'")).unwrap());
        let expected_key = match key { "tab" => tehuti_protocol::KeyName::Tab, "space" => tehuti_protocol::KeyName::Space, _ => tehuti_protocol::KeyName::Escape };
        let expected = vec![Action::Key { key: expected_key, mods: Vec::new() }];
        let mut world = World::default();
        let state = world.run(configured_mouse(contexts), pad_button(ButtonName::Select, ButtonState::Pressed));
        let state = world.run(state, Input::Tick { elapsed: Duration::from_millis(duration) });
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::Apply(_) | Effect::MouseMode(_) | Effect::DispatchPlugin { event: Event::Button { name: ButtonName::Select, .. }, .. })), "View is deferred");
        world.trace.clear();
        let state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
        let state = world.run(state, Input::Tick { elapsed: Duration::from_millis(300_u64.saturating_sub(duration)) });
        if duration <= 300 {
            prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::Apply(_))));
        }
        let state = world.run(state, Input::Tick { elapsed: Duration::from_millis(1) });
        let _state = world.run(state, Input::Tick { elapsed: Duration::from_secs(1) });
        let buttons: Vec<_> = world.trace.iter().filter_map(|effect| if let Effect::QueryPlugin(Event::Button { name: ButtonName::Select, state: button }) = effect { Some(*button) } else { None }).collect();
        prop_assert_eq!(buttons, vec![ButtonState::Pressed, ButtonState::Released]);
        let actual: Vec<_> = world.trace.into_iter().filter_map(|effect| if let Effect::Apply(action) = effect { Some(action) } else { None }).collect();
        prop_assert_eq!(actual, expected);
    }

    #[test]
    fn double_taps_toggle_once_and_slow_second_taps_do_not(
        contexts in arbitrary_contexts(),
        gap in prop_oneof![Just(0_u64), Just(300), Just(301), 0_u64..1000],
        split in 0_u64..1000,
    ) {
        let mut world = World::default();
        let mut state = configured_mouse(contexts);
        for active in [true, false] {
            state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
            state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
            world.trace.clear();
            let first = split.min(gap);
            state = world.run(state, Input::Tick { elapsed: Duration::from_millis(first) });
            state = world.run(state, Input::Tick { elapsed: Duration::from_millis(gap.saturating_sub(first)) });
            state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
            state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
            state = world.run(state, Input::Tick { elapsed: Duration::from_secs(2) });
            let toggles: Vec<_> = world.trace.iter().filter(|effect| matches!(effect, Effect::MouseMode(_))).cloned().collect();
            let expected = if gap <= 300 { vec![Effect::MouseMode(active)] } else { vec![] };
            prop_assert_eq!(toggles, expected);
        }
    }

    #[test]
    fn mouse_mode_swallows_pointer_buttons_before_plugins_and_mappings(
        mut contexts in arbitrary_contexts(),
        name in prop::sample::select(vec![ButtonName::South, ButtonName::East, ButtonName::West, ButtonName::North, ButtonName::LeftBumper, ButtonName::RightBumper, ButtonName::DpadUp, ButtonName::DpadDown, ButtonName::DpadLeft, ButtonName::DpadRight, ButtonName::LeftStick, ButtonName::RightStick]),
        plugin_active in prop::bool::ANY,
    ) {
        let mut world = World { plugin_active, ..World::default() };
        let mut mappings = String::from("app_id = 'pointer-test'\n[buttons]\n");
        for button in ["south", "east", "west", "north", "left_bumper", "right_bumper", "dpad_up", "dpad_down", "dpad_left", "dpad_right", "left_stick", "right_stick"] {
            writeln!(mappings, "{button} = {{ key = 'tab' }}").unwrap();
        }
        contexts.insert(0, tehuti_protocol::parse_context(&mappings).unwrap());
        let initial = configured_mouse(contexts);
        let mut normal = World { plugin_active, ..World::default() };
        let normal_state = normal.run(initial.clone(), pad_button(name, ButtonState::Pressed));
        let _normal_state = normal.run(normal_state, pad_button(name, ButtonState::Released));
        let state = world.run(initial, pad_button(ButtonName::Select, ButtonState::Pressed));
        let state = finish_view_double_tap(&mut world, state);
        let state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
        world.trace.clear();
        let state = world.run(state, pad_button(name, ButtonState::Pressed));
        let _state = world.run(state, pad_button(name, ButtonState::Released));
        if matches!(name, ButtonName::South | ButtonName::East) {
            prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::Apply(_) | Effect::SpeechCommand(_) | Effect::ConfirmSecret(_) | Effect::QueryPlugin(Event::Button { .. }) | Effect::DispatchPlugin { event: Event::Button { .. }, .. })), "click buttons stay in core");
        } else {
            prop_assert!(world.trace.contains(&Effect::Apply(Action::Key { key: KeyName::Tab, mods: Vec::new() })), "other buttons reach their mappings");
            prop_assert_eq!(&world.trace, &normal.trace, "other buttons keep normal plugin and mapping routing");
        }
        let clicks: Vec<_> = world.trace.into_iter().filter(|effect| matches!(effect, Effect::Click { .. })).collect();
        let button = if name == ButtonName::South { Some(PointerButton::Left) } else if name == ButtonName::East { Some(PointerButton::Right) } else { None };
        let expected = button.map_or_else(Vec::new, |button| vec![Effect::Click { button, pressed: true }, Effect::Click { button, pressed: false }]);
        prop_assert_eq!(clicks, expected);
    }
}

proptest! {
    #[test]
    fn exit_and_disconnect_balance_drag_buttons(
        contexts in arbitrary_contexts(),
        disconnect in prop::bool::ANY,
        right in prop::bool::ANY,
    ) {
        let mut world = World::default();
        let state = world.run(configured_mouse(contexts), pad_button(ButtonName::Select, ButtonState::Pressed));
        let state = finish_view_double_tap(&mut world, state);
        let state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
        let name = if right { ButtonName::East } else { ButtonName::South };
        let button = if right { PointerButton::Right } else { PointerButton::Left };
        let state = world.run(state, pad_button(name, ButtonState::Pressed));
        world.trace.clear();
        let state = if disconnect {
            world.run(state, Input::ControllerDisconnected)
        } else {
            let state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
            finish_view_double_tap(&mut world, state)
        };
        let clicks: Vec<_> = world.trace.iter().filter(|effect| matches!(effect, Effect::Click { .. })).cloned().collect();
        prop_assert_eq!(clicks, vec![Effect::Click { button, pressed: false }]);
        prop_assert!(world.trace.contains(&Effect::MouseMode(false)));
        world.trace.clear();
        let _state = world.run(state, Input::Tick { elapsed: Duration::from_secs(20) });
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::Click { .. } | Effect::MouseMode(_))), "cleanup happens once");
    }

    #[test]
    fn full_stick_motion_does_not_depend_on_tick_partition(
        contexts in arbitrary_contexts(),
        parts in prop::collection::vec(1_u64..900_000, 2..80),
        negative in prop::bool::ANY,
    ) {
        let mut world = World::default();
        let state = world.run(configured_mouse(contexts), pad_button(ButtonName::Select, ButtonState::Pressed));
        let state = finish_view_double_tap(&mut world, state);
        let axis = if negative { -1000 } else { 1000 };
        let state = world.run(state, Input::Sticks(Sticks { left: (axis, 0), right: (0, 0) }));
        let mut split = state.clone();
        world.trace.clear();
        for nanos in &parts {
            split = world.run(split, Input::Tick { elapsed: Duration::from_nanos(*nanos) });
        }
        let split_distance: i64 = world.trace.iter().filter_map(|effect| if let Effect::MovePointer { x, y: 0 } = effect { Some(i64::from(*x)) } else { None }).sum();
        world.trace.clear();
        let _state = world.run(state, Input::Tick { elapsed: Duration::from_nanos(parts.iter().sum()) });
        let whole_distance: i64 = world.trace.iter().filter_map(|effect| if let Effect::MovePointer { x, y: 0 } = effect { Some(i64::from(*x)) } else { None }).sum();
        prop_assert_ne!(whole_distance, 0, "a held stick moves between submillisecond wakeups");
        prop_assert_eq!(split_distance, whole_distance, "input wakeups cannot change pointer speed");
    }

    #[test]
    fn stick_motion_is_precise_at_small_deflections_and_accelerates(
        contexts in arbitrary_contexts(),
        small in 1_i16..400,
        large in 600_i16..1001,
        negative in prop::bool::ANY,
    ) {
        let mut world = World::default();
        let state = world.run(configured_mouse(contexts), pad_button(ButtonName::Select, ButtonState::Pressed));
        let mut state = finish_view_double_tap(&mut world, state);
        let mut distances = Vec::new();
        let mut scroll_distances = Vec::new();
        for axis in [small, large] {
            let axis = if negative { axis.saturating_neg() } else { axis };
            state = world.run(state, Input::Sticks(Sticks { left: (axis, 0), right: (0, axis) }));
            world.trace.clear();
            state = world.run(state, Input::Tick { elapsed: Duration::from_millis(10) });
            let motion = world.trace.iter().find_map(|effect| if let Effect::MovePointer { x, y: 0 } = effect { Some(*x) } else { None }).unwrap();
            prop_assert_eq!(motion.signum(), if negative { -1 } else { 1 });
            prop_assert!(world.trace.iter().any(|effect| matches!(effect, Effect::Scroll { x: 0, y } if y.signum() == motion.signum())), "right stick scrolls independently");
            let scroll = world.trace.iter().find_map(|effect| if let Effect::Scroll { x: 0, y } = effect { Some(*y) } else { None }).unwrap();
            scroll_distances.push(scroll.abs());
            distances.push(motion.abs());
        }
        prop_assert!(distances[0] < distances[1]);
        prop_assert!(scroll_distances[0] < scroll_distances[1]);
        prop_assert!(scroll_distances[0] < 1_200_000, "small deflections scroll less than two pixels per tick");
        prop_assert!(distances[0] < 1_600_000, "small deflections move less than two pixels per tick");
    }

    #[test]
    fn disconnect_cancels_a_pending_short_view_mapping(
        mut contexts in arbitrary_contexts(),
        elapsed in 0_u64..2000,
    ) {
        contexts.insert(0, tehuti_protocol::parse_context("app_id = 'mouse-test'\n[buttons.select]\nkey = 'tab'").unwrap());
        let mut world = World::default();
        let state = world.run(configured_mouse(contexts), pad_button(ButtonName::Select, ButtonState::Pressed));
        let state = world.run(state, Input::Tick { elapsed: Duration::from_millis(elapsed) });
        let state = world.run(state, Input::ControllerDisconnected);
        world.trace.clear();
        let state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
        let _state = world.run(state, Input::Tick { elapsed: Duration::from_secs(2) });
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::Apply(_) | Effect::MouseMode(_))));
    }
}

proptest! {
    #[test]
    fn right_stick_scrolls_only_vertically_outside_mouse_mode(
        contexts in arbitrary_contexts(),
        left in (any::<i16>(), any::<i16>()),
        right in (any::<i16>(), prop_oneof![Just(0_i16), any::<i16>()]),
    ) {
        let mut world = World::default();
        let state = world.run(configured_mouse(contexts), Input::Sticks(Sticks { left, right }));
        world.trace.clear();
        let _state = world.run(state, Input::Tick { elapsed: Duration::from_millis(10) });
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::MovePointer { .. })), "normal mode keeps the pointer still");
        let scrolls: Vec<_> = world.trace.iter().filter_map(|effect| {
            if let Effect::Scroll { x, y } = effect { Some((*x, *y)) } else { None }
        }).collect();
        if right.1 == 0 {
            prop_assert!(scrolls.is_empty());
        } else {
            prop_assert_eq!(scrolls.len(), 1);
            prop_assert_eq!(scrolls[0].0, 0);
            prop_assert_eq!(scrolls[0].1.signum(), i32::from(right.1).signum());
        }
    }

    #[test]
    fn right_stick_click_keeps_its_context_binding_while_scrolling(
        mut contexts in arbitrary_contexts(),
        vertical in 1_i16..1001,
    ) {
        contexts.insert(0, tehuti_protocol::parse_context("app_id = 'mouse-test'\n[buttons.right_stick]\nkey = 'tab'").unwrap());
        let mut world = World::default();
        let state = world.run(configured_mouse(contexts), Input::Sticks(Sticks { left: (0, 0), right: (0, vertical) }));
        let state = world.run(state, Input::Tick { elapsed: Duration::from_millis(10) });
        prop_assert!(world.trace.iter().any(|effect| matches!(effect, Effect::Scroll { .. })), "vertical deflection scrolls");
        world.trace.clear();
        let state = world.run(state, pad_button(ButtonName::RightStick, ButtonState::Pressed));
        let _state = world.run(state, pad_button(ButtonName::RightStick, ButtonState::Released));
        prop_assert!(world.trace.contains(&Effect::Apply(Action::Key { key: tehuti_protocol::KeyName::Tab, mods: Vec::new() })), "stick click sends the context key");
    }
}

proptest! {
    #[test]
    fn record_starts_and_transcribes_capture_in_mouse_mode(
        contexts in arbitrary_contexts(),
        plugin_active in prop::bool::ANY,
    ) {
        let mut world = World { plugin_active, ..World::default() };
        let state = world.run(configured_mouse(contexts), Input::Speech(SpeechInput::Available));
        let state = world.run(state, held_long_enough_to_talk(ButtonName::Select, ButtonState::Pressed));
        let state = finish_view_double_tap(&mut world, state);
        let state = world.run(state, held_long_enough_to_talk(ButtonName::Select, ButtonState::Released));
        world.trace.clear();
        let state = world.run(state, held_long_enough_to_talk(ButtonName::Record, ButtonState::Pressed));
        let _state = world.run(state, held_long_enough_to_talk(ButtonName::Record, ButtonState::Released));
        let commands: Vec<_> = world.trace.iter().filter_map(|effect| {
            if let Effect::SpeechCommand(command) = effect { Some(command.clone()) } else { None }
        }).collect();
        prop_assert_eq!(commands, vec![SpeechEffect::Start { session: 0 }, SpeechEffect::Stop { session: 0, transcribe: true }]);
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::Click { .. })), "Record never clicks");
    }

    #[test]
    fn guide_is_reserved_and_start_routes_in_mouse_mode(
        contexts in arbitrary_contexts(),
        plugin_active in prop::bool::ANY,
        name in prop::sample::select(vec![ButtonName::Guide, ButtonName::Start]),
    ) {
        let mut world = World { plugin_active, ..World::default() };
        let state = world.run(configured_mouse(contexts), pad_button(ButtonName::Select, ButtonState::Pressed));
        let state = finish_view_double_tap(&mut world, state);
        let state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
        world.trace.clear();
        let state = world.run(state, pad_button(name, ButtonState::Pressed));
        let _state = world.run(state, pad_button(name, ButtonState::Released));
        let buttons: Vec<_> = world.trace.iter().filter_map(|effect| {
            if let Effect::QueryPlugin(event @ Event::Button { .. }) = effect { Some(event.clone()) } else { None }
        }).collect();
        let expected = if name == ButtonName::Guide { vec![] } else { vec![Event::Button { name, state: ButtonState::Pressed }, Event::Button { name, state: ButtonState::Released }] };
        prop_assert_eq!(buttons, expected);
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::Click { .. })), "Guide and Start never click");
    }
}

#[test]
fn entering_mouse_mode_cancels_recording_and_a_later_release_does_not_restart_it() {
    let mut world = World::default();
    let state = world.run(State::default(), Input::Speech(SpeechInput::Available));
    let state = world.run(state, pad_button(ButtonName::Record, ButtonState::Pressed));
    let state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
    world.trace.clear();
    let state = finish_view_double_tap(&mut world, state);
    assert!(
        world.trace.iter().any(|effect| matches!(
            effect,
            Effect::SpeechCommand(SpeechEffect::Stop {
                transcribe: false,
                ..
            })
        )),
        "entering mouse mode stops capture"
    );
    world.trace.clear();
    let _state = world.run(state, pad_button(ButtonName::Record, ButtonState::Released));
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::SpeechCommand(_))),
        "release after cancellation cannot restart capture"
    );
}

#[test]
fn view_double_tap_toggles_mouse_mode_both_ways_with_the_launcher_open() {
    let mut world = World::default();
    let launcher = crate::launcher::Launcher::new("open", vec![launcher_row("Editor")], None);
    let mut state = world.run(State::default(), Input::Launcher(Box::new(launcher)));
    for active in [true, false] {
        world.trace.clear();
        for _ in 0..2 {
            state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
            state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
        }
        let modes: Vec<_> = world
            .trace
            .iter()
            .filter(|effect| matches!(effect, Effect::MouseMode(_)))
            .collect();
        assert_eq!(modes, vec![&Effect::MouseMode(active)]);
        assert!(state.launcher().is_some(), "the launcher stays open");
    }
}

#[test]
fn escape_still_quits_when_view_toggles_mouse_mode_during_the_chord() {
    let mut world = World::default();
    let mut state = State::default();
    state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
    state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
    for name in [ButtonName::Select, ButtonName::Guide, ButtonName::Start] {
        state = world.run(state, pad_button(name, ButtonState::Pressed));
    }
    let _state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_secs(3),
        },
    );
    assert!(
        world.trace.contains(&Effect::MouseMode(true)),
        "double tapping View toggles mouse mode"
    );
    assert!(
        world.trace.contains(&Effect::Apply(Action::Quit)),
        "escape stays available"
    );
}

#[test]
fn escape_buttons_remain_reserved_inside_mouse_mode() {
    let mut world = World::default();
    let state = world.run(
        State::default(),
        pad_button(ButtonName::Select, ButtonState::Pressed),
    );
    let state = finish_view_double_tap(&mut world, state);
    let mut state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
    world.trace.clear();
    for name in [ButtonName::Guide, ButtonName::Start] {
        state = world.run(state, pad_button(name, ButtonState::Pressed));
    }
    let _state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_secs(3),
        },
    );
    assert_eq!(
        world
            .trace
            .iter()
            .filter(|effect| matches!(effect, Effect::Apply(_)))
            .collect::<Vec<_>>(),
        vec![&Effect::Apply(Action::Quit)],
        "escape never sends keys to the app"
    );
}

proptest! {
    #[test]
    fn double_tap_releases_never_send_the_normal_mapping(
        mut contexts in arbitrary_contexts(),
        taps in 2_usize..8,
        held in 0_u64..=150,
        gap in 0_u64..=150,
    ) {
        contexts.insert(0, tehuti_protocol::parse_context("app_id = 'mouse-test'\n[buttons.select]\nkey = 'tab'").unwrap());
        let mut world = World::default();
        let mut state = configured_mouse(contexts);
        for _ in 0..taps {
            state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
            state = world.run(state, Input::Tick { elapsed: Duration::from_millis(held) });
            state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
            state = world.run(state, Input::Tick { elapsed: Duration::from_millis(gap) });
            state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
            state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
            state = world.run(state, Input::Tick { elapsed: Duration::from_secs(1) });
            prop_assert!(!world.trace.iter().any(|effect| matches!(effect,
                Effect::Apply(_) | Effect::QueryPlugin(Event::Button { name: ButtonName::Select, .. })
                | Effect::DispatchPlugin { event: Event::Button { name: ButtonName::Select, .. }, .. }
            )), "a toggle consumes View through release");
        }
    }

    #[test]
    fn mouse_mode_preserves_escape_with_any_context_and_plugin(
        contexts in arbitrary_contexts(),
        plugin_active in prop::bool::ANY,
    ) {
        let mut world = World { plugin_active, ..World::default() };
        let state = world.run(configured_mouse(contexts), pad_button(ButtonName::Select, ButtonState::Pressed));
        let state = finish_view_double_tap(&mut world, state);
        let mut state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
        world.trace.clear();
        for name in [ButtonName::Guide, ButtonName::Start] {
            state = world.run(state, pad_button(name, ButtonState::Pressed));
        }
        let _state = world.run(state, Input::Tick { elapsed: Duration::from_secs(3) });
        prop_assert!(world.trace.contains(&Effect::Apply(Action::Quit)), "escape remains reachable");
    }
}

#[test]
fn guide_tap_switches_level_inside_mouse_mode() {
    let mut world = World::default();
    let mut state = State::default();
    for button in [
        ButtonState::Pressed,
        ButtonState::Released,
        ButtonState::Pressed,
        ButtonState::Released,
    ] {
        state = world.run(state, pad_button(ButtonName::Select, button));
    }
    assert!(world.trace.contains(&Effect::MouseMode(true)));
    for button in [ButtonState::Pressed, ButtonState::Released] {
        state = world.run(state, pad_button(ButtonName::Guide, button));
    }
    assert_eq!(state.core().level(), crate::Level::Columns);
}

fn speech_event(text: &str) -> Input {
    Input::Event {
        event: Event::Speech {
            text: Text::new(text.into()).unwrap(),
        },
        elapsed: Duration::ZERO,
    }
}

fn tap_button(world: &mut World, state: State, name: ButtonName) -> State {
    let state = world.run(state, pad_button(name, ButtonState::Pressed));
    world.run(state, pad_button(name, ButtonState::Released))
}

fn with_open_keyboard(world: &mut World, state: State) -> State {
    let state = world.run(state, speech_event("keyboard"));
    assert!(state.keyboard().is_open());
    state
}

fn every_button() -> impl Strategy<Value = Event> {
    (
        prop::sample::select(vec![
            ButtonName::South,
            ButtonName::East,
            ButtonName::North,
            ButtonName::West,
            ButtonName::LeftBumper,
            ButtonName::RightBumper,
            ButtonName::Select,
            ButtonName::Record,
            ButtonName::Start,
            ButtonName::Guide,
            ButtonName::LeftStick,
            ButtonName::RightStick,
            ButtonName::DpadUp,
            ButtonName::DpadDown,
            ButtonName::DpadLeft,
            ButtonName::DpadRight,
        ]),
        prop::bool::ANY,
    )
        .prop_map(|(name, pressed)| Event::Button {
            name,
            state: if pressed {
                ButtonState::Pressed
            } else {
                ButtonState::Released
            },
        })
}

proptest! {
    #[test]
    fn keyboard_opens_only_for_speech_or_its_button(
        events in prop::collection::vec(prop_oneof![every_button(), arbitrary_event()], 0..60),
        sticks in prop::collection::vec(any::<(i16, i16, i16, i16)>(), 0..10),
        contexts in arbitrary_contexts(),
    ) {
        let mut world = World::default();
        let app = contexts[0].app_id().to_owned();
        let mut state = configured(contexts, &app);
        for (left_x, left_y, right_x, right_y) in sticks {
            state = world.run(state, Input::Sticks(Sticks { left: (left_x, left_y), right: (right_x, right_y) }));
        }
        for event in events {
            let opens = matches!(&event, Event::Speech { text } if crate::keyboard::is_open_phrase(text.as_str()))
                || matches!(&event, Event::Button { name: ButtonName::North, state: ButtonState::Pressed });
            state = world.run(state, Input::Event { event, elapsed: Duration::from_millis(16) });
            prop_assert!(opens || !state.keyboard().is_open());
            if state.keyboard().is_open() {
                break;
            }
        }
        state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
        if state.core().menu().is_some() {
            state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
            state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
        }
        if state.choice().is_some_and(crate::choice::Open::is_open) {
            state = world.run(state, Input::Tick { elapsed: crate::guide_preview::GUIDE_PREVIEW_WINDOW });
            state = world.run(state, pad_button(ButtonName::East, ButtonState::Released));
            state = tap_button(&mut world, state, ButtonName::East);
        }
        let state = world.run(state, speech_event("keyboard"));
        prop_assert!(state.keyboard().is_open());
    }

    #[test]
    fn speech_while_open_is_dictation_and_never_a_command(
        contexts in arbitrary_contexts(),
        phrase in "[a-z]{1,8}( [a-z]{1,8}){0,3}",
    ) {
        let mut world = World::default();
        let app = contexts[0].app_id().to_owned();
        let state = with_open_keyboard(&mut world, configured(contexts, &app));
        world.trace.clear();
        let state = world.run(state, speech_event(&phrase));
        prop_assert_eq!(state.keyboard().draft(), phrase.as_str());
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::Apply(_) | Effect::QueryPlugin(Event::Speech { .. }))), "dictation never routes");
        let outcomes: Vec<_> = settled(&world.trace).into_iter().map(|(_, outcome)| outcome).collect();
        prop_assert_eq!(outcomes, vec![preview::SpeechOutcome::Typed], "dictation settles once, as typed");
    }

    #[test]
    fn the_open_keyboard_keeps_its_buttons_from_apps_and_plugins(
        contexts in arbitrary_contexts(),
        name in prop::sample::select(vec![ButtonName::South, ButtonName::East, ButtonName::North, ButtonName::West, ButtonName::DpadUp, ButtonName::DpadLeft, ButtonName::LeftBumper, ButtonName::RightBumper]),
    ) {
        let mut world = World { plugin_active: true, ..World::default() };
        let app = contexts[0].app_id().to_owned();
        let state = with_open_keyboard(&mut world, configured(contexts, &app));
        world.trace.clear();
        let _state = tap_button(&mut world, state, name);
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::Apply(_) | Effect::QueryPlugin(Event::Button { .. }) | Effect::ConfirmSecret(_))), "no app or plugin sees the button");
    }
}

#[test]
fn menu_types_the_draft_then_presses_enter_and_stays_open() {
    let mut world = World::default();
    let state = with_open_keyboard(&mut world, State::default());
    let state = world.run(state, speech_event("see you soon"));
    world.trace.clear();
    let state = tap_button(&mut world, state, ButtonName::Start);
    assert!(state.keyboard().is_open());
    assert_eq!(
        world
            .trace
            .iter()
            .filter(|effect| matches!(effect, Effect::Apply(_) | Effect::Chord(_)))
            .collect::<Vec<_>>(),
        vec![
            &Effect::Apply(Action::Text {
                text: Text::new("see you soon".into()).unwrap()
            }),
            &Effect::Chord(crate::keyboard::Chord {
                key: crate::keyboard::ChordKey::Named(KeyName::Enter),
                modifiers: crate::keyboard::Modifiers::default()
            })
        ]
    );
}

#[test]
fn b_closes_without_sending_anything() {
    let mut world = World::default();
    let state = with_open_keyboard(&mut world, State::default());
    let state = world.run(state, speech_event("draft"));
    world.trace.clear();
    let state = tap_button(&mut world, state, ButtonName::East);
    assert!(!state.keyboard().is_open());
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::Apply(_)))
    );
}

#[test]
fn the_keyboard_opens_and_types_in_mouse_mode() {
    let mut world = World::default();
    let mut state = State::default();
    for button in [
        ButtonState::Pressed,
        ButtonState::Released,
        ButtonState::Pressed,
        ButtonState::Released,
    ] {
        state = world.run(state, pad_button(ButtonName::Select, button));
    }
    assert!(world.trace.contains(&Effect::MouseMode(true)));
    let state = with_open_keyboard(&mut world, state);
    world.trace.clear();
    let state = tap_button(&mut world, state, ButtonName::DpadRight);
    let state = tap_button(&mut world, state, ButtonName::South);
    assert_eq!(state.keyboard().draft(), "w");
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::Click { .. }))
    );
}

#[test]
fn right_stick_still_scrolls_while_the_keyboard_is_open() {
    let mut world = World::default();
    let mut state = State::default();
    for button in [
        ButtonState::Pressed,
        ButtonState::Released,
        ButtonState::Pressed,
        ButtonState::Released,
    ] {
        state = world.run(state, pad_button(ButtonName::Select, button));
    }
    let state = with_open_keyboard(&mut world, state);
    let state = world.run(
        state,
        Input::Sticks(Sticks {
            left: (900, 0),
            right: (0, 800),
        }),
    );
    world.trace.clear();
    let _state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(10),
        },
    );
    assert!(
        world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::Scroll { y, .. } if *y > 0))
    );
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::MovePointer { .. })),
        "the left stick picks words instead of moving the pointer"
    );
}

#[test]
fn guide_tap_switches_level_while_open_and_shoulders_then_move_columns() {
    let mut world = World::default();
    let state = with_open_keyboard(&mut world, State::default());
    let state = tap_button(&mut world, state, ButtonName::Guide);
    assert_eq!(state.core().level(), crate::Level::Columns);
    world.trace.clear();
    let state = tap_button(&mut world, state, ButtonName::RightBumper);
    assert!(state.keyboard().is_open());
    assert!(world.trace.contains(&Effect::Apply(Action::Layout {
        action: tehuti_protocol::LayoutAction::FocusColumnRight
    })));
}

#[test]
fn function_keys_dispatch_the_same_actions_as_shoulders_in_each_mode() {
    let context = tehuti_protocol::parse_context(
        "app_id = 'test'\n[buttons]\nleft_bumper = { key = 'left', hold = true }\nright_bumper = { key = 'right', hold = true }",
    )
    .unwrap();
    for columns in [false, true] {
        for keyboard in [false, true] {
            for (code, shoulder) in [(59, ButtonName::LeftBumper), (88, ButtonName::RightBumper)] {
                let mut setup = World::default();
                let mut initial = configured(vec![context.clone()], "test");
                if keyboard {
                    initial = with_open_keyboard(&mut setup, initial);
                }
                if columns {
                    initial = tap_button(&mut setup, initial, ButtonName::Guide);
                }
                assert!(initial.takes_keyboard_shoulder(shoulder, false));
                let mut key_world = World::default();
                let mut pad_world = World::default();
                let mut key_state = initial.clone();
                let mut pad_state = initial;
                let mapped = State::keyboard_shoulder(code).unwrap();
                assert_eq!(mapped, shoulder);
                for button in [ButtonState::Pressed, ButtonState::Released] {
                    key_state = key_world.run(key_state, pad_button(mapped, button));
                    pad_state = pad_world.run(pad_state, pad_button(shoulder, button));
                    for elapsed in [Duration::from_millis(500), Duration::from_secs(1)] {
                        key_state = key_world.run(key_state, Input::Tick { elapsed });
                        pad_state = pad_world.run(pad_state, Input::Tick { elapsed });
                    }
                }
                assert_eq!(key_world.trace, pad_world.trace);
                assert_eq!(key_state.keyboard(), pad_state.keyboard());
            }
        }
    }
}

#[test]
fn function_keys_stay_with_the_app_when_shoulders_do_nothing_or_pass_through() {
    for config in ["app_id = 'test'", "app_id = 'test'\n[pad]\npassthrough = true"] {
        let context = tehuti_protocol::parse_context(config).unwrap();
        let mut state = configured(vec![context], "test");
        for code in [59, 88] {
            assert!(!state.takes_keyboard_shoulder(State::keyboard_shoulder(code).unwrap(), false));
        }
        state = tap_button(&mut World::default(), state, ButtonName::Guide);
        for code in [59, 88] {
            assert!(state.takes_keyboard_shoulder(State::keyboard_shoulder(code).unwrap(), false));
        }
    }
    assert_eq!(State::keyboard_shoulder(60), None);
}

#[test]
fn function_keys_use_reserved_shoulders_for_talk_even_in_passthrough() {
    for (code, shoulder) in [(59, ButtonName::LeftBumper), (88, ButtonName::RightBumper)] {
        let context = tehuti_protocol::parse_context("app_id = 'test'\n[pad]\npassthrough = true").unwrap();
        let mut setup = World::default();
        let mut initial = configured(vec![context], "test");
        initial.core_mut().set_controller_push_to_talk(Some(shoulder));
        initial = setup.run(initial, Input::Speech(SpeechInput::Available));
        assert!(initial.takes_keyboard_shoulder(shoulder, false));
        let mut key_world = World::default();
        let mut pad_world = World::default();
        let mut key_state = initial.clone();
        let mut pad_state = initial;
        for button in [ButtonState::Pressed, ButtonState::Released] {
            key_state = key_world.run(
                key_state,
                held_long_enough_to_talk(State::keyboard_shoulder(code).unwrap(), button),
            );
            pad_state = pad_world.run(pad_state, held_long_enough_to_talk(shoulder, button));
        }
        assert_eq!(key_world.trace, pad_world.trace);
        assert!(
            key_world
                .trace
                .contains(&Effect::SpeechCommand(SpeechEffect::Start { session: 0 }))
        );
        assert!(
            key_world
                .trace
                .contains(&Effect::SpeechCommand(SpeechEffect::Stop {
                    session: 0,
                    transcribe: true,
                }))
        );
    }
}

#[test]
fn function_keys_follow_plugin_ownership_for_unmapped_shoulders() {
    let state = configured(Vec::new(), "test");
    for code in [59, 88] {
        let shoulder = State::keyboard_shoulder(code).unwrap();
        assert!(!state.takes_keyboard_shoulder(shoulder, false));
        assert!(state.takes_keyboard_shoulder(shoulder, true));
    }
}

#[test]
fn escape_chord_quits_while_the_keyboard_is_open() {
    let mut world = World::default();
    let mut state = with_open_keyboard(&mut world, State::default());
    state = world.run(state, speech_event("unsent"));
    for name in [ButtonName::Guide, ButtonName::Start] {
        state = world.run(state, pad_button(name, ButtonState::Pressed));
    }
    let _state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_secs(3),
        },
    );
    assert_eq!(
        world
            .trace
            .iter()
            .filter(|effect| matches!(effect, Effect::Apply(_)))
            .collect::<Vec<_>>(),
        vec![&Effect::Apply(Action::Quit)],
        "Start inside the chord never sends the draft"
    );
}

#[test]
fn start_first_escape_chord_quits_without_sending_while_open() {
    let mut world = World::default();
    let mut state = with_open_keyboard(&mut world, State::default());
    state = world.run(state, speech_event("unsent"));
    for name in [ButtonName::Start, ButtonName::Guide] {
        state = world.run(state, pad_button(name, ButtonState::Pressed));
    }
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_secs(3),
        },
    );
    let _state = world.run(state, pad_button(ButtonName::Start, ButtonState::Released));
    assert_eq!(
        world
            .trace
            .iter()
            .filter(|effect| matches!(effect, Effect::Apply(_)))
            .collect::<Vec<_>>(),
        vec![&Effect::Apply(Action::Quit)],
        "Start pressed before Guide joins the chord and never sends"
    );
}

proptest! {
    #[test]
    fn field_policy_uses_the_configured_button(
        mode in prop::sample::select(vec!["open", "button", "off"]),
        opening in prop::sample::select(vec![("Y", ButtonName::North), ("west", ButtonName::West)]),
        mouse in prop::bool::ANY,
        events in prop::collection::vec(every_button(), 0..30),
    ) {
        let context = tehuti_protocol::parse_context(&format!(
            "app_id = 'editor'\n[buttons]\n[keyboard]\non_text_field = '{mode}'\nbutton = '{}'", opening.0
        )).unwrap();
        let mut world = World::default();
        let mut state = configured(vec![context], "editor");
        if mouse {
            for _ in 0..2 {
                state = tap_button(&mut world, state, ButtonName::Select);
            }
        }
        state = world.run(state, Input::TextField { active: true, changed: true, kind: crate::keyboard::FieldKind::Normal });
        prop_assert!(!state.keyboard().is_open());
        state = tap_button(&mut world, state, ButtonName::East);
        let mut held = Vec::new();
        for event in events {
            let opens = (mode != "off" && matches!(event, Event::Button { name, state: ButtonState::Pressed } if name == opening.1))
                || (state.core().level() == crate::Level::Columns
                    && matches!(event, Event::Button { name: ButtonName::North, state: ButtonState::Pressed }));
            if let Event::Button { name, state: button } = event {
                held.retain(|down| *down != name);
                if button == ButtonState::Pressed {
                    held.push(name);
                }
            }
            state = world.run(state, Input::Event { event, elapsed: Duration::ZERO });
            if state.keyboard().is_open() {
                prop_assert!(opens);
                held.retain(|down| !matches!(down, ButtonName::Guide | ButtonName::East));
                state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
                state = world.run(state, pad_button(ButtonName::East, ButtonState::Released));
                state = tap_button(&mut world, state, ButtonName::East);
            }
            state = world.run(state, Input::TextField { active: true, changed: false, kind: crate::keyboard::FieldKind::Normal });
            prop_assert!(!state.keyboard().is_open());
        }
        state = world.run(state, Input::TextField { active: true, changed: true, kind: crate::keyboard::FieldKind::Normal });
        prop_assert!(!state.keyboard().is_open());
    }
}

#[test]
fn configured_button_opens_the_keyboard() {
    let context = tehuti_protocol::parse_context(
        "app_id = 'editor'\n[buttons]\n[keyboard]\non_text_field = 'button'\nbutton = 'west'",
    )
    .unwrap();
    let mut world = World::default();
    let state = configured(vec![context], "editor");
    let state = world.run(
        state,
        Input::TextField {
            active: true,
            changed: true,
            kind: crate::keyboard::FieldKind::Normal,
        },
    );
    let state = tap_button(&mut world, state, ButtonName::West);
    assert!(
        state.keyboard().is_open(),
        "the configured opening button opens the keyboard"
    );
}

#[test]
fn inactive_fields_pass_the_opening_button_to_the_context() {
    let context =
        tehuti_protocol::parse_context("app_id = 'editor'\n[buttons]\nnorth = { key = 'tab' }").unwrap();
    let mut world = World::default();
    let state = configured(vec![context], "editor");
    let state = tap_button(&mut world, state, ButtonName::North);
    assert!(!state.keyboard().is_open());
    assert!(world.trace.contains(&Effect::Apply(Action::Key {
        key: tehuti_protocol::KeyName::Tab,
        mods: Vec::new()
    })));
}

#[test]
fn application_keyboard_options_inherit_the_global_context() {
    let global = tehuti_protocol::parse_context(
        "app_id = '*'\n[buttons]\n[keyboard]\non_text_field = 'off'\nbutton = 'west'",
    )
    .unwrap();
    let local =
        tehuti_protocol::parse_context("app_id = 'editor'\n[buttons]\n[keyboard]\non_text_field = 'button'")
            .unwrap();
    let state = configured(vec![global, local], "editor");
    assert_eq!(
        state.core().keyboard_config(),
        (tehuti_protocol::OnTextField::Button, ButtonName::West)
    );
}

#[test]
fn password_fields_ignore_record_and_speech_even_with_keyboard_closed() {
    for passthrough in [false, true] {
        let context = tehuti_protocol::parse_context(&format!(
            "app_id = 'org.example.Emulator'\nbuttons = {{}}\n[pad]\npassthrough = {passthrough}"
        ))
        .unwrap();
        password_fields_in_context(&configured(vec![context], "org.example.Emulator"));
    }
}

fn password_fields_in_context(base: &State) {
    for open in [false, true] {
        let mut world = World::default();
        let mut state = world.run(base.clone(), Input::Speech(SpeechInput::Available));
        state = world.run(
            state,
            Input::TextField {
                active: true,
                changed: true,
                kind: crate::keyboard::FieldKind::Password,
            },
        );
        if open {
            state = world.run(state, pad_button(ButtonName::North, ButtonState::Pressed));
        }
        world.trace.clear();
        for event in [
            Event::Button {
                name: ButtonName::Record,
                state: ButtonState::Pressed,
            },
            Event::Button {
                name: ButtonName::Record,
                state: ButtonState::Released,
            },
            Event::Speech {
                text: Text::new("keyboard".into()).unwrap(),
            },
        ] {
            state = world.run(
                state,
                Input::Event {
                    event,
                    elapsed: Duration::ZERO,
                },
            );
        }
        assert_eq!(state.keyboard().is_open(), open && !state.core().passthrough());
        assert!(state.keyboard().password_field_active());
        assert_eq!(state.keyboard().draft(), "");
        assert_eq!(
            world
                .trace
                .iter()
                .filter(|effect| **effect == Effect::PasswordSpeechIgnored)
                .count(),
            3
        );
        assert!(!world.trace.iter().any(|effect| matches!(
            effect,
            Effect::SpeechCommand(_)
                | Effect::Apply(_)
                | Effect::DispatchPlugin {
                    event: Event::Speech { .. },
                    ..
                }
        )));
    }
}

#[test]
fn entering_password_field_cancels_capture_without_transcribing() {
    let mut world = World::default();
    let mut state = State::default();
    for input in [SpeechInput::Available, SpeechInput::Press] {
        state = world.run(state, Input::Speech(input));
    }
    world.trace.clear();
    state = world.run(
        state,
        Input::TextField {
            active: true,
            changed: true,
            kind: crate::keyboard::FieldKind::Password,
        },
    );
    assert!(world.trace.contains(&Effect::SpeechCommand(SpeechEffect::Stop {
        session: 0,
        transcribe: false,
    })));
    state = world.run(
        state,
        Input::TextField {
            active: false,
            changed: false,
            kind: crate::keyboard::FieldKind::Normal,
        },
    );
    assert!(!state.keyboard().password_field_active());
}

fn terminal_by_context(open_on_app_level: Option<bool>) -> State {
    let option = open_on_app_level.map_or_else(String::new, |opens| format!("open_on_app_level = {opens}\n"));
    let context = tehuti_protocol::parse_context(&format!(
        "app_id = 'console'\n[buttons]\n[keyboard]\nterminal = true\non_text_field = 'open'\n{option}"
    ))
    .unwrap();
    configured(vec![context], "console")
}

fn terminal_field() -> Input {
    Input::TextField {
        active: true,
        changed: true,
        kind: crate::keyboard::FieldKind::Terminal,
    }
}

fn applied(world: &World) -> Vec<&Effect> {
    world
        .trace
        .iter()
        .filter(|effect| matches!(effect, Effect::Apply(_)))
        .collect()
}

proptest! {
    #[test]
    fn focusing_a_terminal_or_its_field_never_opens_the_keyboard(
        mode in prop::sample::select(vec!["open", "button", "off"]),
        by_context in prop::bool::ANY,
        events in prop::collection::vec(every_button(), 0..30),
    ) {
        let terminal = if by_context { "terminal = true\n" } else { "" };
        let context = tehuti_protocol::parse_context(&format!(
            "app_id = 'console'\n[buttons]\n[keyboard]\non_text_field = '{mode}'\n{terminal}"
        )).unwrap();
        let mut world = World::default();
        let mut state = configured(vec![context], "console");
        state = world.run(state, Input::TextField {
            active: true,
            changed: true,
            kind: if by_context { crate::keyboard::FieldKind::Normal } else { crate::keyboard::FieldKind::Terminal },
        });
        prop_assert!(!state.keyboard().is_open());
        for event in events {
            let opens = (mode != "off" || state.core().level() == crate::Level::Columns)
                && matches!(event, Event::Button { name: ButtonName::North, state: ButtonState::Pressed });
            state = world.run(state, Input::Event { event, elapsed: Duration::ZERO });
            if opens {
                break;
            }
            prop_assert!(!state.keyboard().is_open(), "only Y opens it in a terminal");
        }
    }
}

#[test]
fn a_guide_tap_into_app_level_never_opens_the_terminal_keyboard() {
    for state in [
        terminal_by_context(None),
        World::default().run(State::default(), terminal_field()),
    ] {
        let mut world = World::default();
        let state = tap_button(&mut world, state, ButtonName::Guide);
        assert_eq!(state.core().level(), crate::Level::Columns);
        assert!(!state.keyboard().is_open());
        let state = tap_button(&mut world, state, ButtonName::Guide);
        assert!(!state.keyboard().is_open());
        assert!(state.keyboard().terminal());
    }
}

#[test]
fn a_context_can_keep_the_guide_tap_from_opening_the_terminal_keyboard() {
    let mut world = World::default();
    let mut state = terminal_by_context(Some(false));
    for _ in 0..2 {
        state = tap_button(&mut world, state, ButtonName::Guide);
    }
    assert_eq!(state.core().level(), crate::Level::App);
    assert!(!state.keyboard().is_open());
}

#[test]
fn guide_taps_outside_terminals_never_open_the_keyboard() {
    let mut world = World::default();
    let mut state = State::default();
    for _ in 0..2 {
        state = tap_button(&mut world, state, ButtonName::Guide);
    }
    assert!(!state.keyboard().is_open());
}

#[test]
fn b_closes_the_keyboard_in_terminals_and_other_applications() {
    for state in [terminal_by_context(None), State::default()] {
        let mut world = World::default();
        let state = with_open_keyboard(&mut world, state);
        let state = world.run(state, speech_event("echo hello"));
        world.trace.clear();
        let state = tap_button(&mut world, state, ButtonName::East);
        assert!(!state.keyboard().is_open());
        assert!(
            !world
                .trace
                .iter()
                .any(|effect| matches!(effect, Effect::Apply(_) | Effect::Chord(_)))
        );
    }
}

#[test]
fn menu_types_a_composed_terminal_draft_then_presses_enter() {
    for initial in [
        terminal_by_context(None),
        World::default().run(State::default(), terminal_field()),
    ] {
        let mut world = World::default();
        let state = with_open_keyboard(&mut world, initial);
        let state = world.run(state, speech_event("echo"));
        let state = tap_button(&mut world, state, ButtonName::North);
        let state = tap_button(&mut world, state, ButtonName::South);
        assert_eq!(state.keyboard().draft(), "echo q");
        world.trace.clear();
        let state = tap_button(&mut world, state, ButtonName::Start);
        assert!(state.keyboard().is_open());
        assert_eq!(state.keyboard().draft(), "");
        assert_eq!(
            world
                .trace
                .iter()
                .filter(|effect| matches!(effect, Effect::Apply(_) | Effect::Chord(_)))
                .collect::<Vec<_>>(),
            vec![
                &Effect::Apply(Action::Text {
                    text: Text::new("echo q".into()).unwrap()
                }),
                &Effect::Chord(crate::keyboard::Chord {
                    key: crate::keyboard::ChordKey::Named(KeyName::Enter),
                    modifiers: crate::keyboard::Modifiers::default()
                })
            ]
        );
    }
}

#[test]
fn terminal_strip_keys_send_only_the_key_and_keep_the_draft() {
    let mut world = World::default();
    let mut state = with_open_keyboard(&mut world, terminal_by_context(None));
    state = world.run(state, speech_event("ls"));
    state = tap_button(&mut world, state, ButtonName::DpadUp);
    state = tap_button(&mut world, state, ButtonName::DpadLeft);
    world.trace.clear();
    let state = tap_button(&mut world, state, ButtonName::South);
    assert!(state.keyboard().is_open());
    assert_eq!(state.keyboard().draft(), "ls");
    assert_eq!(applied(&world), Vec::<&Effect>::new());
    assert!(world.trace.contains(&Effect::Chord(crate::keyboard::Chord {
        key: crate::keyboard::ChordKey::Named(tehuti_protocol::KeyName::Tab),
        modifiers: crate::keyboard::Modifiers::default(),
    })));
}

#[test]
fn dictation_into_a_terminal_keeps_commas_and_full_stops() {
    let mut world = World::default();
    let state = with_open_keyboard(&mut world, terminal_by_context(None));
    let state = world.run(state, speech_event("Claude, --model, sonnet. notes.txt"));
    assert_eq!(state.keyboard().draft(), "Claude, --model, sonnet. notes.txt");
}

#[test]
fn typed_speech_into_a_terminal_keeps_commas_and_full_stops() {
    let context = tehuti_protocol::parse_context(
        "app_id = 'console'\nunmatched_speech = 'type'\n[buttons]\n[keyboard]\nterminal = true",
    )
    .unwrap();
    let mut world = World::default();
    let state = configured(vec![context], "console");
    let _state = world.run(state, speech_event("git, status."));
    assert_eq!(
        applied(&world),
        vec![&Effect::Apply(Action::Text {
            text: Text::new("git, status. ".into()).unwrap()
        })]
    );
}

proptest! {
    #[test]
    fn guide_gestures_stay_above_contexts_and_plugins_in_every_mode(
        contexts in arbitrary_contexts(),
        plugin_active in any::<bool>(),
    ) {
        for mode in 0..3 {
            for millis in [499, 500] {
                let mut world = World { plugin_active, ..World::default() };
                let app = contexts[0].app_id().to_owned();
                let mut state = configured(contexts.clone(), &app);
                if mode == 1 {
                    state = tap_button(&mut world, state, ButtonName::Select);
                    state = tap_button(&mut world, state, ButtonName::Select);
                    prop_assert!(world.trace.contains(&Effect::MouseMode(true)));
                } else if mode == 2 {
                    state = with_open_keyboard(&mut world, state);
                }
                world.trace.clear();
                state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
                state = world.run(state, Input::Tick { elapsed: Duration::from_millis(millis) });
                state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
                if millis == 499 {
                    prop_assert_eq!(state.core().level(), crate::Level::Columns);
                    prop_assert!(state.core().menu().is_none());
                } else {
                    prop_assert_eq!(state.core().level(), crate::Level::App);
                    prop_assert!(state.core().menu().is_some());
                    state = tap_button(&mut world, state, ButtonName::Guide);
                    prop_assert!(state.core().menu().is_none());
                    prop_assert_eq!(state.core().level(), crate::Level::App);
                }
                prop_assert_eq!(state.keyboard().is_open(), mode == 2);
                prop_assert!(!world.trace.iter().any(|effect| matches!(effect,
                    Effect::Apply(_) | Effect::SettingsMode(_)
                    | Effect::PersistMode(_)
                    | Effect::RunMenuCommand(_)
                    | Effect::Click { .. } | Effect::DispatchPlugin { event: Event::Button { .. }, .. }
                )), "Guide gestures never reach applications or plugins");
            }
        }
    }
}

proptest! {
    #[test]
    fn menu_reachable_and_escapable_in_every_mode(
        contexts in arbitrary_contexts(),
        plugin_active in any::<bool>(),
        mode in 0u8..3,
        close_with_guide in any::<bool>(),
        held in prop::sample::select(vec![ButtonName::DpadDown, ButtonName::Record, ButtonName::South]),
    ) {
        let mut world = World { plugin_active, ..World::default() };
        let app = contexts[0].app_id().to_owned();
        let mut state = configured(contexts, &app);
        if mode == 1 {
            for button in [ButtonState::Pressed, ButtonState::Released, ButtonState::Pressed, ButtonState::Released] {
                state = world.run(state, pad_button(ButtonName::Select, button));
            }
        } else if mode == 2 {
            state = world.run(state, Input::TextField {
                active: true, changed: true, kind: crate::keyboard::FieldKind::Terminal,
            });
            state = world.run(state, speech_event("keyboard"));
            prop_assert!(state.keyboard().is_open());
        }
        state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
        state = world.run(state, Input::Tick { elapsed: Duration::from_millis(500) });
        prop_assert!(state.core().menu().is_some());
        prop_assert_eq!(state.core().level(), crate::Level::App);
        state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
        world.trace.clear();
        state = world.run(state, pad_button(held, ButtonState::Pressed));
        let close = if close_with_guide { ButtonName::Guide } else { ButtonName::East };
        state = world.run(state, pad_button(close, ButtonState::Pressed));
        state = world.run(state, pad_button(close, ButtonState::Released));
        state = world.run(state, pad_button(held, ButtonState::Released));
        prop_assert!(state.core().menu().is_none());
        prop_assert_eq!(state.core().level(), crate::Level::App);
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect,
            Effect::Apply(_) | Effect::SettingsMode(_)
                    | Effect::PersistMode(_)
                    | Effect::RunMenuCommand(_)
            | Effect::Click { .. } | Effect::DispatchPlugin { event: Event::Button { .. }, .. }
        )), "closing the menu never reaches applications or plugins");
    }

    #[test]
    fn emergency_escape_works_without_drawing_or_plugin_replies(
        contexts in arbitrary_contexts(),
        plugin_active in any::<bool>(),
    ) {
        let mut world = World { plugin_active, ..World::default() };
        let app = contexts[0].app_id().to_owned();
        let mut state = configured(contexts, &app);
        state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
        state = world.run(state, Input::Tick { elapsed: Duration::from_millis(500) });
        prop_assert!(state.core().menu().is_some());
        state = world.run(state, pad_button(ButtonName::Start, ButtonState::Pressed));
        world.trace.clear();
        state = world.run(state, Input::Tick { elapsed: Duration::from_millis(2999) });
        prop_assert!(!world.trace.contains(&Effect::Apply(Action::Quit)));
        let _state = world.run(state, Input::Tick { elapsed: Duration::from_millis(1) });
        prop_assert!(world.trace.contains(&Effect::Apply(Action::Quit)));
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::SettingsMode(_)
                    | Effect::PersistMode(_)
                    | Effect::RunMenuCommand(_))));
    }
}

fn settings_event(world: &mut World, state: State, event: Event) -> State {
    world.run(
        state,
        Input::Event {
            event,
            elapsed: Duration::ZERO,
        },
    )
}

fn open_display(world: &mut World) -> State {
    open_display_with(
        world,
        vec![
            "1920x1080@60".into(),
            "3840x2160@60".into(),
            "3840x2160@120".into(),
        ],
        0,
    )
}

/// Display page with focus on the second resolution tile.
fn open_display_expanded(world: &mut World) -> State {
    let state = open_display(world);
    settings_button(world, state, ButtonName::DpadRight)
}

fn open_display_with(world: &mut World, modes: Vec<String>, current: usize) -> State {
    let state = world.run(State::default(), Input::DisplayModes { modes, current });
    let state = settings_event(
        world,
        state,
        Event::Speech {
            text: Text::new("Pop the hood.".into()).unwrap(),
        },
    );
    settings_button(world, state, ButtonName::South)
}

fn settings_button(world: &mut World, state: State, name: ButtonName) -> State {
    let state = settings_event(
        world,
        state,
        Event::Button {
            name,
            state: ButtonState::Released,
        },
    );
    settings_event(
        world,
        state,
        Event::Button {
            name,
            state: ButtonState::Pressed,
        },
    )
}

#[test]
fn wallpaper_preview_saves_and_cancel_restores_saved_choice() {
    let mut world = World::default();
    let state = world.run(
        State::default(),
        Input::Wallpapers {
            names: vec!["apteribis".into(), "bostrychia".into()],
            locked: vec![false, false],
            current: 0,
        },
    );
    let state = settings_event(
        &mut world,
        state,
        Event::Speech {
            text: Text::new("Pop the hood.".into()).unwrap(),
        },
    );
    let state = settings_button(&mut world, state, ButtonName::DpadDown);
    let state = settings_button(&mut world, state, ButtonName::DpadDown);
    let state = settings_button(&mut world, state, ButtonName::South);
    assert_eq!(state.settings().page, Page::Wallpaper);
    let state = settings_button(&mut world, state, ButtonName::DpadDown);
    assert!(world.trace.contains(&Effect::WallpaperPreview(1)));
    let state = settings_button(&mut world, state, ButtonName::East);
    assert!(world.trace.contains(&Effect::WallpaperPreview(0)));
    let state = settings_button(&mut world, state, ButtonName::South);
    let state = settings_button(&mut world, state, ButtonName::DpadDown);
    let state = settings_button(&mut world, state, ButtonName::South);
    assert_eq!(state.settings().wallpaper_current, 1);
    assert!(world.trace.contains(&Effect::WallpaperSave(1)));
}

#[test]
fn settings_navigation_is_bounded_and_consumes_client_input() {
    let mut world = World::default();
    let mut state = open_display(&mut world);
    assert!(state.settings().open);
    assert_eq!(state.settings().page, Page::Display);
    world.trace.clear();
    for _ in 0..3 {
        state = settings_button(&mut world, state, ButtonName::DpadDown);
    }
    assert_eq!(state.settings().display_focus.row, 3, "font follows scale");
    for _ in 0..8 {
        state = settings_button(&mut world, state, ButtonName::DpadRight);
    }
    assert_eq!(
        state.settings().display_focus.col,
        1,
        "right stops at the last font"
    );
    for _ in 0..8 {
        state = settings_button(&mut world, state, ButtonName::DpadDown);
    }
    assert_eq!(
        state.settings().display_focus.row,
        4,
        "down stops at the corner row"
    );
    for _ in 0..8 {
        state = settings_button(&mut world, state, ButtonName::DpadRight);
    }
    assert_eq!(
        state.settings().display_focus.col,
        5,
        "right stops at the last corner tile"
    );
    for _ in 0..8 {
        state = settings_button(&mut world, state, ButtonName::DpadUp);
    }
    assert_eq!(state.settings().display_focus.row, 0, "up stops at the first row");
    assert!(
        !world.trace.iter().any(|effect| matches!(
            effect,
            Effect::Apply(_)
                | Effect::ConfirmSecret(_)
                | Effect::SettingsMode(_)
                | Effect::SettingsScale(_)
                | Effect::SettingsBarFont(_)
                | Effect::SettingsBarCorner(_)
                | Effect::SetUpdateChannel(_)
                | Effect::SettingsModalityLog(_)
        )),
        "moving applies nothing"
    );
    state = settings_button(&mut world, state, ButtonName::East);
    assert!(state.settings().open);
    assert_eq!(state.settings().page, Page::Categories);
    state = settings_button(&mut world, state, ButtonName::East);
    assert!(!state.settings().open);
}

#[test]
fn successful_mode_apply_starts_countdown_and_south_confirms_once() {
    let mut world = World::default();
    let state = open_display_expanded(&mut world);
    world.trace.clear();
    let state = settings_button(&mut world, state, ButtonName::South);
    assert!(world.trace.contains(&Effect::SettingsMode(1)));
    assert_eq!(state.settings().remaining, None);
    world.trace.clear();
    let state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_secs(20),
        },
    );
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::SettingsMode(_) | Effect::PersistMode(_)))
    );
    let state = world.run(state, Input::ModeApplied(Some(1)));
    assert_eq!(state.settings().current, 1);
    assert_eq!(state.settings().remaining, Some(Duration::from_secs(15)));
    let state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_secs(14),
        },
    );
    assert_eq!(state.settings().remaining, Some(Duration::from_secs(1)));
    world.trace.clear();
    let state = settings_button(&mut world, state, ButtonName::South);
    assert!(world.trace.contains(&Effect::PersistMode(1)));
    assert_eq!(state.settings().remaining, None);
    world.trace.clear();
    let state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_secs(20),
        },
    );
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::SettingsMode(_) | Effect::PersistMode(_)))
    );
    assert_eq!(state.settings().current, 1);
}

#[test]
fn unconfirmed_mode_reverts_at_fifteen_seconds_without_persisting() {
    for final_tick in [Duration::from_secs(1), Duration::from_secs(20)] {
        let mut world = World::default();
        let state = open_display_expanded(&mut world);
        let state = settings_button(&mut world, state, ButtonName::South);
        let state = world.run(state, Input::ModeApplied(Some(1)));
        world.trace.clear();
        let state = world.run(
            state,
            Input::Tick {
                elapsed: Duration::from_secs(14),
            },
        );
        assert!(!world.trace.contains(&Effect::SettingsMode(0)));
        let state = world.run(state, Input::Tick { elapsed: final_tick });
        assert!(world.trace.contains(&Effect::SettingsMode(0)));
        assert!(
            !world
                .trace
                .iter()
                .any(|effect| matches!(effect, Effect::PersistMode(_)))
        );
        let state = world.run(state, Input::ModeApplied(Some(0)));
        assert_eq!(state.settings().current, 0);
        assert_eq!(state.settings().remaining, None);
    }
}

#[test]
fn rejected_modes_keep_current_choice_and_do_not_offer_confirmation() {
    let mut world = World::default();
    let state = open_display_expanded(&mut world);
    let state = settings_button(&mut world, state, ButtonName::South);
    let state = world.run(state, Input::ModeApplied(None));
    assert_eq!(state.settings().current, 0);
    assert!(state.settings().failed());
    assert_eq!(state.settings().remaining, None);
    world.trace.clear();
    let _state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_secs(30),
        },
    );
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::SettingsMode(_) | Effect::PersistMode(_)))
    );
}

#[test]
fn east_and_the_global_phrase_cancel_mode_preview() {
    for event in [
        Event::Button {
            name: ButtonName::East,
            state: ButtonState::Pressed,
        },
        Event::Speech {
            text: Text::new("POP THE HOOD".into()).unwrap(),
        },
    ] {
        let mut world = World::default();
        let state = open_display_expanded(&mut world);
        let state = settings_button(&mut world, state, ButtonName::South);
        let state = world.run(state, Input::ModeApplied(Some(1)));
        world.trace.clear();
        let backs = matches!(event, Event::Button { .. });
        let state = settings_event(&mut world, state, event);
        assert!(world.trace.contains(&Effect::SettingsMode(0)));
        assert_eq!(state.settings().open, backs);
        assert_eq!(state.settings().page, Page::Categories);
        assert_eq!(state.settings().remaining, None);
    }
}

#[test]
fn closing_during_apply_reverts_after_the_backend_reports_success() {
    let mut world = World::default();
    let state = open_display_expanded(&mut world);
    let state = settings_button(&mut world, state, ButtonName::South);
    let state = settings_event(
        &mut world,
        state,
        Event::Speech {
            text: Text::new("Pop the hood.".into()).unwrap(),
        },
    );
    assert!(!state.settings().open);
    world.trace.clear();
    let state = world.run(state, Input::ModeApplied(Some(1)));
    assert!(world.trace.contains(&Effect::SettingsMode(0)));
    assert_eq!(state.settings().remaining, None);
    let state = world.run(state, Input::ModeApplied(Some(0)));
    assert_eq!(state.settings().current, 0);
}

#[test]
fn confirmation_at_the_deadline_cannot_persist_the_expired_preview() {
    let mut world = World::default();
    let state = open_display_expanded(&mut world);
    let state = settings_button(&mut world, state, ButtonName::South);
    let state = world.run(state, Input::ModeApplied(Some(1)));
    world.trace.clear();
    let _state = world.run(
        state,
        Input::Event {
            event: Event::Button {
                name: ButtonName::South,
                state: ButtonState::Pressed,
            },
            elapsed: Duration::from_secs(15),
        },
    );
    assert!(world.trace.contains(&Effect::SettingsMode(0)));
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::PersistMode(_)))
    );
}

fn mode_names(resolutions: &[(u32, Vec<u32>)]) -> Vec<String> {
    resolutions
        .iter()
        .flat_map(|(width, rates)| rates.iter().map(move |rate| format!("{width}x1080@{rate}")))
        .collect()
}

fn arbitrary_resolutions() -> impl Strategy<Value = Vec<(u32, Vec<u32>)>> {
    prop::collection::vec(prop::collection::btree_set(24_u32..240, 1..5), 1..6).prop_map(|sets| {
        sets.into_iter()
            .enumerate()
            .map(|(index, rates)| {
                (
                    1000_u32.saturating_add(u32::try_from(index).unwrap_or(0)),
                    rates.into_iter().collect(),
                )
            })
            .collect()
    })
}

proptest! {
    #[test]
    fn the_refresh_row_always_lists_the_rates_of_the_focused_resolution(
        resolutions in arbitrary_resolutions(),
        moves in prop::collection::vec(0_u8..4, 0..40),
    ) {
        let mut world = World::default();
        let modes = mode_names(&resolutions);
        let mut state = open_display_with(&mut world, modes.clone(), 0);
        for direction in moves {
            let button = [ButtonName::DpadUp, ButtonName::DpadDown, ButtonName::DpadLeft, ButtonName::DpadRight][usize::from(direction)];
            state = settings_button(&mut world, state, button);
            let settings = state.settings();
            let focus = settings.display_focus;
            let resolution_names = settings.resolutions();
            let resolution = resolution_names.get(settings.display_resolution);
            prop_assert!(resolution.is_some(), "a resolution tile is always selected");
            let expected: Vec<usize> = modes
                .iter()
                .enumerate()
                .filter(|(_, mode)| mode.split('@').next() == resolution.map(String::as_str))
                .map(|(index, _)| index)
                .collect();
            prop_assert_eq!(settings.refresh_modes(settings.display_resolution), expected);
            if focus.row == 0 {
                prop_assert_eq!(focus.col, settings.display_resolution, "row 2 follows row 1's focus");
            }
            let rows = settings.display_rows();
            prop_assert!(focus.row < rows.len() && focus.col < rows[focus.row], "focus stays on a tile");
        }
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::SettingsMode(_) | Effect::PersistMode(_))), "moving applies nothing");
    }

    #[test]
    fn a_resolution_tile_applies_a_mode_of_that_resolution(
        resolutions in arbitrary_resolutions(),
        target in 0_usize..6,
    ) {
        let mut world = World::default();
        let modes = mode_names(&resolutions);
        let mut state = open_display_with(&mut world, modes.clone(), 0);
        let target = target.min(resolutions.len().saturating_sub(1));
        for _ in 0..target {
            state = settings_button(&mut world, state, ButtonName::DpadRight);
        }
        world.trace.clear();
        let _state = settings_button(&mut world, state, ButtonName::South);
        let applied: Vec<usize> = world.trace.iter().filter_map(|effect| {
            if let Effect::SettingsMode(index) = effect { Some(*index) } else { None }
        }).collect();
        if target == 0 {
            prop_assert!(applied.is_empty(), "the active resolution has nothing to apply");
        } else {
            prop_assert_eq!(applied.len(), 1);
            let mode = modes.get(applied[0]).cloned().unwrap_or_default();
            let wanted = format!("{}x1080@", resolutions[target].0);
            prop_assert!(mode.starts_with(&wanted));
        }
    }

    #[test]
    fn a_refresh_tile_applies_exactly_its_mode(
        resolutions in arbitrary_resolutions(),
        right in 0_usize..6,
        along in 0_usize..6,
    ) {
        let mut world = World::default();
        let modes = mode_names(&resolutions);
        let mut state = open_display_with(&mut world, modes, 0);
        let right = right.min(resolutions.len().saturating_sub(1));
        for _ in 0..right {
            state = settings_button(&mut world, state, ButtonName::DpadRight);
        }
        state = settings_button(&mut world, state, ButtonName::DpadDown);
        let rates = state.settings().refresh_modes(right);
        let along = along.min(rates.len().saturating_sub(1));
        for _ in 0..along {
            state = settings_button(&mut world, state, ButtonName::DpadRight);
        }
        world.trace.clear();
        let _state = settings_button(&mut world, state, ButtonName::South);
        let wanted = rates[along];
        if wanted == 0 {
            prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::SettingsMode(_))));
        } else {
            prop_assert!(world.trace.contains(&Effect::SettingsMode(wanted)));
        }
    }
}

fn settings_hints(state: &State) -> Vec<String> {
    state
        .settings()
        .button_hint()
        .iter()
        .map(|piece| piece.text(&|_| true))
        .collect()
}

#[test]
fn settings_button_hints_show_a_and_b_through_navigation_and_confirmation() {
    let mut world = World::default();
    let state = open_display(&mut world);
    assert_eq!(
        settings_hints(&state),
        ["D-pad", "Move", "A", "Apply", "B", "Back"]
    );
    let state = settings_button(&mut world, state, ButtonName::DpadRight);
    let state = settings_button(&mut world, state, ButtonName::South);
    let state = world.run(state, Input::ModeApplied(Some(1)));
    assert_eq!(settings_hints(&state), ["A", "Keep this mode"]);
    let state = settings_button(&mut world, state, ButtonName::South);
    assert_eq!(
        settings_hints(&state),
        ["D-pad", "Move", "A", "Apply", "B", "Back"]
    );
    let state = settings_button(&mut world, state, ButtonName::East);
    let state = settings_button(&mut world, state, ButtonName::East);
    assert_eq!(
        settings_hints(&state),
        ["D-pad", "Move", "A", "Open", "B", "Close"]
    );
}

proptest! {
    #[test]
    fn settings_keeps_speech_commands_and_transcript_mapping(plugin_active in prop::bool::ANY) {
        let context = tehuti_protocol::parse_context("app_id = 'voice-test'\n[buttons]\n[speech.snapshot]\nnotify = 'capture'").unwrap();
        let mut world = World { plugin_active, ..World::default() };
        let state = configured(vec![context], "voice-test");
        let state = settings_event(&mut world, state, Event::Speech { text: Text::new("pop the hood".into()).unwrap() });
        let state = world.run(state, Input::Speech(SpeechInput::Available));
        let state = settings_button(&mut world, state, ButtonName::Record);
        let state = world.run(state, held_long_enough_to_talk(ButtonName::Record, ButtonState::Released));
        prop_assert!(world.trace.contains(&Effect::SpeechCommand(SpeechEffect::Stop { session: 0, transcribe: true })), "record transcribes while settings is open");
        world.trace.clear();
        let text = Text::new("Snapshot.".into()).unwrap();
        let state = world.run(state, Input::Speech(SpeechInput::Transcript { session: 0, text: text.clone() }));
        let expected = Action::Notice { text: Text::new("capture".into()).unwrap() };
        prop_assert!(state.settings().open);
        prop_assert!(world.trace.iter().any(|effect| matches!(effect, Effect::TranscriptReceived { session: 0, admitted: true, number: Some(_), .. })), "transcript is admitted");
        let admitted_number = world.trace.iter().find_map(|effect| if let Effect::TranscriptReceived { number, .. } = effect { *number } else { None });
        let settled_numbers: Vec<_> = settled(&world.trace).into_iter().map(|(number, _)| number).collect();
        prop_assert_eq!(settled_numbers, vec![admitted_number], "the admitted transcript settles under its own number");
        prop_assert!(world.trace.iter().any(|effect| matches!(effect, Effect::SpeechRouted { said: Said::Words { text: routed, matched: Some(verb), first: Some(first), fuzzy: None }, .. } if *routed == text && verb == "snapshot" && *first == expected)), "transcript is mapped while settings is open");
        prop_assert!(world.trace.contains(&Effect::Apply(expected)));
    }
}

#[test]
fn settings_confirmation_requires_a_release_after_the_apply_press() {
    let mut world = World::default();
    let state = open_display_expanded(&mut world);
    let state = settings_button(&mut world, state, ButtonName::South);
    let mut state = world.run(state, Input::ModeApplied(Some(1)));
    world.trace.clear();
    for _ in 0..3 {
        state = settings_event(
            &mut world,
            state,
            Event::Button {
                name: ButtonName::South,
                state: ButtonState::Pressed,
            },
        );
    }
    assert_eq!(state.settings().remaining, Some(Duration::from_secs(15)));
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::PersistMode(_)))
    );
    let _state = settings_button(&mut world, state, ButtonName::South);
    assert!(world.trace.contains(&Effect::PersistMode(1)));
}

#[test]
fn system_menu_settings_entry_opens_the_view_without_a_shell_command() {
    let mut world = World::default();
    let mut state = world.run(
        State::default(),
        pad_button(ButtonName::Guide, ButtonState::Pressed),
    );
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(500),
        },
    );
    state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
    let index = crate::menu::ITEMS
        .iter()
        .position(|command| *command == crate::menu::Command::Settings)
        .unwrap();
    for _ in 0..index {
        state = tap_button(&mut world, state, ButtonName::DpadDown);
    }
    world.trace.clear();
    state = tap_button(&mut world, state, ButtonName::South);
    assert!(state.settings().open);
    assert!(state.core().menu().is_none());
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::RunMenuCommand(_)))
    );
}

#[test]
fn guide_closes_settings_and_preserves_menu_and_emergency_escape() {
    let mut world = World::default();
    let state = open_display(&mut world);
    let mut state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
    assert!(!state.settings().open);
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(500),
        },
    );
    assert!(state.core().menu().is_some());
    state = world.run(state, pad_button(ButtonName::Start, ButtonState::Pressed));
    world.trace.clear();
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(2999),
        },
    );
    assert!(!world.trace.contains(&Effect::Apply(Action::Quit)));
    let _state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(1),
        },
    );
    assert!(world.trace.contains(&Effect::Apply(Action::Quit)));
}

#[test]
fn b_backs_out_of_settings_without_forwarding_its_release_to_the_application() {
    let mut world = World::default();
    let state = open_display(&mut world);
    world.trace.clear();
    let state = tap_button(&mut world, state, ButtonName::East);
    assert!(state.settings().open);
    let state = tap_button(&mut world, state, ButtonName::East);
    assert!(!state.settings().open);
    assert!(!world.trace.iter().any(|effect| matches!(
        effect,
        Effect::Apply(_)
            | Effect::DispatchPlugin {
                event: Event::Button { .. },
                ..
            }
    )));
}

#[test]
fn emergency_escape_survives_switching_and_the_confirmation_countdown() {
    for applied in [false, true] {
        let mut world = World::default();
        let state = open_display_expanded(&mut world);
        let mut state = settings_button(&mut world, state, ButtonName::South);
        if applied {
            state = world.run(state, Input::ModeApplied(Some(1)));
            assert_eq!(state.settings().remaining, Some(Duration::from_secs(15)));
        }
        assert!(state.settings().open);
        state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
        state = world.run(state, pad_button(ButtonName::Start, ButtonState::Pressed));
        world.trace.clear();
        state = world.run(
            state,
            Input::Tick {
                elapsed: Duration::from_millis(2999),
            },
        );
        assert!(!world.trace.contains(&Effect::Apply(Action::Quit)));
        let _state = world.run(
            state,
            Input::Tick {
                elapsed: Duration::from_millis(1),
            },
        );
        assert!(world.trace.contains(&Effect::Apply(Action::Quit)));
    }
}

#[test]
fn south_held_before_opening_cannot_enter_display_until_released() {
    let mut world = World::default();
    let state = world.run(
        State::default(),
        pad_button(ButtonName::South, ButtonState::Pressed),
    );
    let state = settings_event(
        &mut world,
        state,
        Event::Speech {
            text: Text::new("Pop the hood".into()).unwrap(),
        },
    );
    let state = world.run(state, pad_button(ButtonName::South, ButtonState::Pressed));
    assert!(state.settings().open);
    assert_eq!(state.settings().page, Page::Categories);
    let state = settings_button(&mut world, state, ButtonName::South);
    assert_eq!(state.settings().page, Page::Display);
}

#[test]
fn open_settings_takes_only_its_voice_phrase_from_contexts_and_plugins() {
    for plugin_active in [false, true] {
        let context = tehuti_protocol::parse_context(
            "app_id = 'example-app'\n[buttons]\n[speech.snapshot]\nnotify = 'capture'",
        )
        .unwrap();
        let mut world = World {
            plugin_active,
            ..World::default()
        };
        let state = configured(vec![context], "example-app");
        let state = settings_event(
            &mut world,
            state,
            Event::Speech {
                text: Text::new("Pop the hood".into()).unwrap(),
            },
        );
        assert!(state.settings().open);
        let opened = settled(&world.trace);
        assert!(
            opened.len() == 1 && matches!(opened[0].1, preview::SpeechOutcome::Ran(_)),
            "opening settings settles once, as a command that ran: {opened:?}"
        );
        world.trace.clear();
        let text = Text::new("Snapshot.".into()).unwrap();
        let state = settings_event(&mut world, state, Event::Speech { text: text.clone() });
        let expected = Action::Notice {
            text: Text::new("capture".into()).unwrap(),
        };
        assert!(state.settings().open);
        assert!(world.trace.iter().any(|effect| matches!(
            effect,
            Effect::SpeechRouted { said: Said::Words { text: routed, matched: Some(verb), first: Some(first), fuzzy: None }, .. }
                if *routed == text && verb == "snapshot" && *first == expected
        )));
        assert!(world.trace.contains(&Effect::Apply(expected)));
    }
}

#[test]
fn menu_taps_send_and_configured_holds_dictate_into_the_open_keyboard() {
    for configured_ptt in [false, true] {
        for held_ms in [0, 299, 300, 700] {
            let context = tehuti_protocol::parse_context(&format!(
                "app_id = '*'\npush_to_talk = [{}]\n[buttons]",
                if configured_ptt { "'start'" } else { "'record'" }
            ))
            .unwrap();
            let mut world = World::default();
            let state = State::new(crate::State::with_contexts(vec![context]));
            let state = world.run(state, Input::Speech(SpeechInput::Available));
            let state = with_open_keyboard(&mut world, state);
            let state = world.run(state, speech_event("hello"));
            world.trace.clear();
            let state = world.run(state, pad_button(ButtonName::Start, ButtonState::Pressed));
            let state = world.run(
                state,
                Input::Tick {
                    elapsed: Duration::from_millis(held_ms),
                },
            );
            let talks = configured_ptt && held_ms >= 300;
            assert_eq!(
                world
                    .trace
                    .contains(&Effect::SpeechCommand(SpeechEffect::Start { session: 0 })),
                talks,
                "configured={configured_ptt}, held={held_ms}"
            );
            let state = world.run(state, pad_button(ButtonName::Start, ButtonState::Released));
            assert_eq!(
                world.trace.contains(&Effect::SpeechCommand(SpeechEffect::Stop {
                    session: 0,
                    transcribe: true
                })),
                talks
            );
            assert_menu_draft_delivery(&world, talks);
            assert!(state.keyboard().is_open());
            assert_eq!(state.keyboard().draft(), if talks { "hello" } else { "" });
            if talks {
                let state = world.run(
                    state,
                    Input::Speech(SpeechInput::Transcript {
                        session: 0,
                        text: Text::new("world".into()).unwrap(),
                    }),
                );
                assert_eq!(state.keyboard().draft(), "hello world");
            }
        }
    }
}

fn assert_menu_draft_delivery(world: &World, talks: bool) {
    let sent: Vec<_> = world
        .trace
        .iter()
        .filter(|effect| matches!(effect, Effect::Apply(_) | Effect::Chord(_)))
        .cloned()
        .collect();
    assert_eq!(
        sent,
        if talks {
            vec![]
        } else {
            vec![
                Effect::Apply(Action::Text {
                    text: Text::new("hello".into()).unwrap(),
                }),
                Effect::Chord(crate::keyboard::Chord {
                    key: crate::keyboard::ChordKey::Named(KeyName::Enter),
                    modifiers: crate::keyboard::Modifiers::default(),
                }),
            ]
        }
    );
}

#[test]
fn holding_y_on_the_open_keyboard_dictates_and_a_tap_types_a_space() {
    for (held, talks) in [
        (Duration::from_millis(100), false),
        (crate::keyboard::TALK_HOLD, true),
    ] {
        let mut world = World::default();
        let state = world.run(State::default(), Input::Speech(SpeechInput::Available));
        let state = with_open_keyboard(&mut world, state);
        world.trace.clear();
        let state = world.run(state, pad_button(ButtonName::North, ButtonState::Pressed));
        let state = world.run(state, Input::Tick { elapsed: held });
        let state = world.run(state, pad_button(ButtonName::North, ButtonState::Released));
        let commands: Vec<_> = world
            .trace
            .iter()
            .filter_map(|effect| {
                if let Effect::SpeechCommand(command) = effect {
                    Some(command.clone())
                } else {
                    None
                }
            })
            .collect();
        let expected = if talks {
            vec![
                SpeechEffect::Start { session: 0 },
                SpeechEffect::Stop {
                    session: 0,
                    transcribe: true,
                },
            ]
        } else {
            Vec::new()
        };
        assert_eq!(commands, expected, "{held:?}");
        assert_eq!(state.keyboard().draft(), if talks { "" } else { " " });
    }
}

#[test]
fn controller_menu_binding_records_in_normal_and_passthrough_contexts() {
    for passthrough in [false, true] {
        let context = tehuti_protocol::parse_context(&format!(
            "app_id = 'game'\n[buttons]\n[pad]\npassthrough = {passthrough}"
        ))
        .unwrap();
        let mut world = World::default();
        let state = State::new(crate::State::with_contexts(vec![context]));
        let state = world.run(
            state,
            Input::ControllerBindings(std::collections::BTreeMap::from([(
                "Elite".into(),
                ButtonName::Start,
            )])),
        );
        let state = world.run(state, Input::ActiveController("Elite".into()));
        let state = world.run(state, Input::Speech(SpeechInput::Available));
        let state = world.run(
            state,
            Input::Event {
                event: Event::Focus {
                    app_id: Some("game".into()),
                    title: String::new(),
                },
                elapsed: Duration::ZERO,
            },
        );
        let state = world.run(
            state,
            held_long_enough_to_talk(ButtonName::Start, ButtonState::Pressed),
        );
        let _state = world.run(
            state,
            held_long_enough_to_talk(ButtonName::Start, ButtonState::Released),
        );
        let commands: Vec<_> = world
            .trace
            .iter()
            .filter_map(|effect| {
                if let Effect::SpeechCommand(command) = effect {
                    Some(command.clone())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            commands,
            vec![
                SpeechEffect::Start { session: 0 },
                SpeechEffect::Stop {
                    session: 0,
                    transcribe: true
                },
            ],
            "passthrough={passthrough}"
        );
    }
}

#[test]
fn controller_ptt_uses_global_buttons_and_defaults_to_share() {
    for (app_id, setting, name, talks, sends_key) in [
        ("*", "", ButtonName::Record, true, false),
        ("*", "", ButtonName::Start, false, true),
        ("*", "push_to_talk = ['start']", ButtonName::Start, true, false),
        ("*", "push_to_talk = ['start']", ButtonName::Record, false, false),
        ("*", "push_to_talk = []", ButtonName::Record, false, false),
        (
            "record-fixture",
            "[pad]\nrecord_action = { keys = 'enter', force = true }\npush_to_talk = ['select']",
            ButtonName::Record,
            false,
            true,
        ),
        (
            "record-fixture",
            "[pad]\nrecord_action = { keys = 'enter', force = true }\npush_to_talk = ['select']",
            ButtonName::Select,
            true,
            false,
        ),
    ] {
        let context = tehuti_protocol::parse_context(&format!(
            "app_id = '{app_id}'\n{setting}\n[buttons]\nstart = {{ key = 'enter' }}"
        ))
        .unwrap();
        let mut world = World::default();
        let state = configured(vec![context], app_id);
        let state = world.run(state, Input::Speech(SpeechInput::Available));
        let state = world.run(state, held_long_enough_to_talk(name, ButtonState::Pressed));
        let _state = world.run(state, held_long_enough_to_talk(name, ButtonState::Released));
        let commands = record_speech_commands(&world);
        let expected = if talks {
            vec![
                SpeechEffect::Start { session: 0 },
                SpeechEffect::Stop {
                    session: 0,
                    transcribe: true,
                },
            ]
        } else {
            Vec::new()
        };
        assert_eq!(commands, expected, "{setting}, {name:?}");
        assert_eq!(
            world.trace.contains(&Effect::Apply(Action::Key {
                key: tehuti_protocol::KeyName::Enter,
                mods: Vec::new()
            })),
            sends_key
        );
    }
}

#[test]
fn a_paddle_named_by_string_talks_when_configured() {
    for (setting, label, talks) in [
        ("push_to_talk = ['paddle_1']", "paddle_1", true),
        ("push_to_talk = ['paddle_4']", "paddle_4", true),
        ("push_to_talk = ['paddle_4']", "paddle_1", false),
    ] {
        let name: ButtonName = toml::Value::String(label.into()).try_into().unwrap();
        let context = tehuti_protocol::parse_context(&format!(
            "app_id = '*'\n{setting}\n[buttons]\npaddle_1 = {{ key = 'enter' }}\npaddle_4 = {{ key = 'enter' }}"
        ))
        .unwrap();
        let mut world = World::default();
        let state = State::new(crate::State::with_contexts(vec![context]));
        let state = world.run(state, Input::Speech(SpeechInput::Available));
        let state = world.run(state, pad_button(name, ButtonState::Pressed));
        let _state = world.run(state, pad_button(name, ButtonState::Released));
        let started = world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::SpeechCommand(SpeechEffect::Start { .. })));
        assert_eq!(started, talks, "{setting}, {name:?}");
    }
}

#[test]
fn configured_start_ptt_preserves_guide_start_escape() {
    let context =
        tehuti_protocol::parse_context("app_id = '*'\npush_to_talk = ['start']\n[buttons]").unwrap();
    let mut world = World::default();
    let state = State::new(crate::State::with_contexts(vec![context]));
    let mut state = world.run(state, Input::Speech(SpeechInput::Available));
    for name in [ButtonName::Guide, ButtonName::Start] {
        state = world.run(state, pad_button(name, ButtonState::Pressed));
    }
    let _state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_secs(3),
        },
    );
    assert!(world.trace.contains(&Effect::Apply(Action::Quit)));
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::SpeechCommand(_)))
    );
}

#[test]
fn display_scale_tile_applies_immediately_without_mode_confirmation() {
    let mut world = World::default();
    let mut state = open_display(&mut world);
    state = settings_button(&mut world, state, ButtonName::DpadDown);
    state = settings_button(&mut world, state, ButtonName::DpadDown);
    state = settings_button(&mut world, state, ButtonName::DpadRight);
    state = settings_button(&mut world, state, ButtonName::DpadRight);
    assert_eq!(
        state.settings().scale.get(),
        1,
        "moving over scale tiles changes nothing"
    );
    world.trace.clear();
    state = settings_button(&mut world, state, ButtonName::South);
    assert_eq!(state.settings().scale.get(), 3);
    assert!(state.settings().remaining.is_none());
    assert!(
        world
            .trace
            .contains(&Effect::SettingsScale(core::num::NonZeroU32::new(3).unwrap()))
    );
}

#[test]
fn bar_font_tile_applies_only_on_confirm() {
    let mut world = World::default();
    let mut state = open_display(&mut world);
    for _ in 0..3 {
        state = settings_button(&mut world, state, ButtonName::DpadDown);
    }
    state = settings_button(&mut world, state, ButtonName::DpadRight);
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::SettingsBarFont(_)))
    );
    let _state = settings_button(&mut world, state, ButtonName::South);
    assert!(
        world
            .trace
            .contains(&Effect::SettingsBarFont(crate::bar::Font::Bitmap))
    );
}

proptest! {
    #[test]
    fn passthrough_keeps_only_escape_and_record(
        mapping in arbitrary_mapping(),
        mut contexts in arbitrary_contexts(),
        buttons in prop::collection::vec(prop::sample::select(vec![ButtonName::South, ButtonName::East, ButtonName::North, ButtonName::West, ButtonName::Select, ButtonName::LeftBumper, ButtonName::RightBumper, ButtonName::Start]), 1..32),
    ) {
        let context = tehuti_protocol::parse_context(&format!("app_id = 'org.example.Emulator'\n[buttons]\neast = {mapping}\nnorth = {mapping}\n[pad]\npassthrough = true")).unwrap();
        contexts.insert(0, context);
        let mut state = configured(contexts, "org.example.Emulator");
        let mut world = World { plugin_active: true, ..World::default() };
        state = world.run(state, Input::Speech(SpeechInput::Available));
        for name in buttons {
            for button in [ButtonState::Pressed, ButtonState::Released] {
                state = world.run(state, held_long_enough_to_talk(name, button));
            }
        }
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::Apply(_) | Effect::DispatchPlugin { .. } | Effect::ConfirmSecret(_) | Effect::Chord(_) | Effect::Click { .. } | Effect::MouseMode(_) | Effect::SpeechCommand(_))), "passthrough suppresses other controller actions");
        state = world.run(state, held_long_enough_to_talk(ButtonName::Record, ButtonState::Pressed));
        state = world.run(state, held_long_enough_to_talk(ButtonName::Record, ButtonState::Released));
        let commands: Vec<_> = world.trace.iter().filter_map(|effect| if let Effect::SpeechCommand(command) = effect { Some(command.clone()) } else { None }).collect();
        prop_assert_eq!(commands, vec![SpeechEffect::Start { session: 0 }, SpeechEffect::Stop { session: 0, transcribe: true }]);
        for name in [ButtonName::Guide, ButtonName::Start] {
            state = world.run(state, held_long_enough_to_talk(name, ButtonState::Pressed));
        }
        state = world.run(state, Input::Tick { elapsed: Duration::from_secs(3) });
        prop_assert!(world.trace.contains(&Effect::Apply(Action::Quit)));
        prop_assert!(state.core().menu().is_none());
        prop_assert_eq!(state.core().level(), crate::Level::App);
        state = world.event(state, focus("org.example.Editor"));
        prop_assert!(!state.core().passthrough());
        world.trace.clear();
        let _state = world.run(state, held_long_enough_to_talk(ButtonName::South, ButtonState::Pressed));
        prop_assert!(world.trace.iter().any(|effect| matches!(effect, Effect::ConfirmSecret(_))));
    }
}

proptest! {
    #[test]
    fn passthrough_ptt_chord_starts_once_and_stops_on_either_release(reverse in any::<bool>()) {
        let context = tehuti_protocol::parse_context(include_str!("../../../../examples/emulator/context.toml")).unwrap();
        let mut state = configured(vec![context], "org.example.Emulator");
        let mut world = World::default();
        state = world.run(state, Input::Speech(SpeechInput::Available));
        let buttons = if reverse { [ButtonName::LeftBumper, ButtonName::Select] } else { [ButtonName::Select, ButtonName::LeftBumper] };
        state = world.run(state, held_long_enough_to_talk(buttons[0], ButtonState::Pressed));
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::SpeechCommand(_))));
        state = world.run(state, held_long_enough_to_talk(buttons[1], ButtonState::Pressed));
        state = world.run(state, held_long_enough_to_talk(buttons[1], ButtonState::Pressed));
        state = world.run(state, held_long_enough_to_talk(ButtonName::South, ButtonState::Pressed));
        state = world.run(state, held_long_enough_to_talk(buttons[0], ButtonState::Released));
        let commands: Vec<_> = world.trace.iter().filter_map(|effect| if let Effect::SpeechCommand(command) = effect { Some(command.clone()) } else { None }).collect();
        prop_assert_eq!(commands, vec![SpeechEffect::Start { session: 0 }, SpeechEffect::Stop { session: 0, transcribe: true }]);
        state = world.run(state, held_long_enough_to_talk(buttons[0], ButtonState::Pressed));
        state = world.event(state, focus("org.example.Editor"));
        prop_assert!(world.trace.contains(&Effect::SpeechCommand(SpeechEffect::Stop { session: 1, transcribe: false })), "focus cancels passthrough PTT");
        state = world.event(state, focus("org.example.Emulator"));
        world.trace.clear();
        let _state = world.run(state, held_long_enough_to_talk(buttons[0], ButtonState::Pressed));
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::SpeechCommand(_))));
    }
}

/// Disagreement fixed in #800 step 3: a passthrough context with no list of its own used to talk
/// on Record whatever the global list said; now it follows the global list like every other mode.
#[test]
fn passthrough_without_its_own_list_talks_on_the_global_buttons() {
    let global = tehuti_protocol::parse_context("app_id = '*'\npush_to_talk = ['start']\n[buttons]").unwrap();
    let app = tehuti_protocol::parse_context(
        "app_id = 'org.example.Emulator'\n[buttons]\n[pad]\npassthrough = true",
    )
    .unwrap();
    let mut state = configured(vec![app, global], "org.example.Emulator");
    let mut world = World::default();
    state = world.run(state, Input::Speech(SpeechInput::Available));
    state = world.run(state, pad_button(ButtonName::Record, ButtonState::Pressed));
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::SpeechCommand(_)))
    );
    state = world.run(state, pad_button(ButtonName::Start, ButtonState::Pressed));
    assert!(
        world
            .trace
            .contains(&Effect::SpeechCommand(SpeechEffect::Start { session: 0 }))
    );
    let _state = world.run(state, pad_button(ButtonName::Start, ButtonState::Released));
}

#[test]
fn title_updates_reach_plugins_without_cancelling_capture() {
    let mut world = World::default();
    let mut state = world.event(State::default(), focus("editor"));
    for input in [SpeechInput::Available, SpeechInput::Press] {
        state = world.run(state, Input::Speech(input));
    }
    world.trace.clear();
    state = world.run(
        state,
        Input::FocusTitle {
            app_id: Some("editor".into()),
            title: "Updated document".into(),
        },
    );
    assert_eq!(state.core().bar().segments()[1].text, "Updated document");
    assert!(world.trace.iter().any(|effect| matches!(
        effect,
        Effect::DispatchPlugin { event: Event::Focus { title, .. }, .. }
            if title == "Updated document"
    )));
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::SpeechCommand(SpeechEffect::Stop { .. })))
    );
    world.trace.clear();
    state = world.run(
        state,
        Input::Tick {
            elapsed: SHORTEST_TAKE,
        },
    );
    let _state = world.run(state, Input::Speech(SpeechInput::Release));
    assert!(world.trace.iter().any(|effect| matches!(
        effect,
        Effect::SpeechCommand(SpeechEffect::Stop { transcribe: true, .. })
    )));
}

#[test]
fn focus_changes_cancel_capture_even_with_the_same_application() {
    for app_id in ["editor", "browser"] {
        let mut world = World::default();
        let mut state = world.event(State::default(), focus("editor"));
        for input in [SpeechInput::Available, SpeechInput::Press] {
            state = world.run(state, Input::Speech(input));
        }
        world.trace.clear();
        let _state = world.event(state, focus(app_id));
        assert!(world.trace.iter().any(|effect| matches!(
            effect,
            Effect::SpeechCommand(SpeechEffect::Stop {
                transcribe: false,
                ..
            })
        )));
    }
}

#[test]
fn y_opening_obeys_fields_terminals_and_context_overrides() {
    for (terminal, kind) in [
        (false, crate::keyboard::FieldKind::Normal),
        (true, crate::keyboard::FieldKind::Normal),
        (false, crate::keyboard::FieldKind::Terminal),
    ] {
        for active in [false, true] {
            for global_mode in ["button", "open", "off"] {
                for local_mode in [None, Some("button"), Some("open"), Some("off")] {
                    let global = tehuti_protocol::parse_context(&format!(
                        "app_id = '*'\n[buttons]\n[keyboard]\non_text_field = '{global_mode}'"
                    ))
                    .unwrap();
                    let local_option =
                        local_mode.map_or_else(String::new, |mode| format!("on_text_field = '{mode}'\n"));
                    let local = tehuti_protocol::parse_context(&format!(
                        "app_id = 'sample'\n[buttons]\nnorth = {{ key = 'tab' }}\n[keyboard]\nterminal = {terminal}\n{local_option}"
                    )).unwrap();
                    let mut world = World::default();
                    let state = configured(vec![global, local], "sample");
                    let state = world.run(
                        state,
                        Input::TextField {
                            active,
                            changed: true,
                            kind,
                        },
                    );
                    assert!(!state.keyboard().is_open());
                    let state = tap_button(&mut world, state, ButtonName::North);
                    let allowed = match local_mode.unwrap_or(global_mode) {
                        "open" => true,
                        "off" => false,
                        _ => terminal || active,
                    };
                    assert_eq!(
                        state.keyboard().is_open(),
                        allowed,
                        "terminal={terminal}, kind={kind:?}, active={active}, global={global_mode}, local={local_mode:?}"
                    );
                    if allowed {
                        assert_eq!(state.keyboard().draft(), "");
                        let state = tap_button(&mut world, state, ButtonName::North);
                        assert_eq!(state.keyboard().draft(), " ");
                    } else {
                        assert!(world.trace.contains(&Effect::Apply(Action::Key {
                            key: tehuti_protocol::KeyName::Tab,
                            mods: Vec::new(),
                        })));
                    }
                }
            }
        }
    }
}

fn takeback_context(ptt: &str) -> State {
    configured(
        vec![
            tehuti_protocol::parse_context(&format!(
                "app_id = 'org.example.Game'\nbuttons = {{}}\n[pad]\npassthrough = true\npush_to_talk = {ptt}"
            ))
            .unwrap(),
        ],
        "org.example.Game",
    )
}

proptest! {
    #[test]
    fn passthrough_sticks_and_global_buttons_stay_with_the_application(
        mut contexts in arbitrary_contexts(),
        mapping in arbitrary_mapping(),
        right_y in 1_i16..=1000,
    ) {
        for passthrough in [false, true] {
            let context = tehuti_protocol::parse_context(&format!("app_id = 'org.example.Game'\nbuttons = {{}}\n[pad]\npassthrough = {passthrough}")).unwrap();
            let global = tehuti_protocol::parse_context(&format!("app_id = '*'\n[buttons]\nwest = {mapping}")).unwrap();
            contexts.insert(0, global);
            contexts.insert(0, context);
            let mut world = World::default();
            let mut state = configured(contexts.clone(), "org.example.Game");
            state = world.run(state, Input::Sticks(Sticks { left: (1000, 1000), right: (1000, right_y) }));
            state = world.run(state, Input::Tick { elapsed: Duration::from_millis(10) });
            prop_assert_eq!(world.trace.iter().any(|effect| matches!(effect, Effect::Scroll { y, .. } if *y > 0)), !passthrough);
            world.trace.clear();
            state = world.run(state, pad_button(ButtonName::South, ButtonState::Pressed));
            prop_assert_eq!(world.trace.contains(&Effect::Apply(Action::Key { key: tehuti_protocol::KeyName::Enter, mods: Vec::new() })), !passthrough);
            world.trace.clear();
            state = world.run(state, pad_button(ButtonName::West, ButtonState::Pressed));
            prop_assert_eq!(world.trace.iter().any(|effect| matches!(effect, Effect::Apply(_))), !passthrough);
            for button in [ButtonState::Pressed, ButtonState::Released, ButtonState::Pressed, ButtonState::Released] {
                state = world.run(state, pad_button(ButtonName::Select, button));
            }
            world.trace.clear();
            state = world.run(state, Input::Sticks(Sticks { left: (1000, 1000), right: (1000, right_y) }));
            let _state = world.run(state, Input::Tick { elapsed: Duration::from_millis(10) });
            prop_assert_eq!(world.trace.iter().any(|effect| matches!(effect, Effect::MovePointer { .. })), !passthrough);
        }
    }

    #[test]
    fn passthrough_shoulders_follow_the_focus_level(mapping in arbitrary_mapping()) {
        let context = tehuti_protocol::parse_context("app_id = 'org.example.Game'\nbuttons = {}\n[pad]\npassthrough = true").unwrap();
        let global = tehuti_protocol::parse_context(&format!("app_id = '*'\n[buttons]\nleft_bumper = {mapping}\nright_bumper = {mapping}")).unwrap();
        let mut state = configured(vec![context, global], "org.example.Game");
        let mut world = World::default();
        for columns in [false, true] {
            world.trace.clear();
            for name in [ButtonName::LeftBumper, ButtonName::RightBumper] {
                for button in [ButtonState::Pressed, ButtonState::Released] {
                    state = world.run(state, pad_button(name, button));
                }
            }
            let actions: Vec<_> = world.trace.iter().filter_map(|effect| if let Effect::Apply(action) = effect { Some(action.clone()) } else { None }).collect();
            if columns {
                prop_assert_eq!(actions, vec![Action::Layout { action: tehuti_protocol::LayoutAction::FocusColumnLeft }, Action::Layout { action: tehuti_protocol::LayoutAction::FocusColumnRight }]);
            } else {
                prop_assert!(actions.is_empty());
            }
            for button in [ButtonState::Pressed, ButtonState::Released] {
                state = world.run(state, pad_button(ButtonName::Guide, button));
            }
            prop_assert_eq!(state.core().level(), if columns { crate::Level::App } else { crate::Level::Columns });
        }
    }

    #[test]
    fn columns_level_takes_the_pad_from_passthrough(mapping in arbitrary_mapping()) {
        let context = tehuti_protocol::parse_context("app_id = 'org.example.Game'\nbuttons = {}\n[pad]\npassthrough = true").unwrap();
        let global = tehuti_protocol::parse_context(&format!("app_id = '*'\n[buttons]\nright_stick = {mapping}")).unwrap();
        let mut state = configured(vec![context, global], "org.example.Game");
        let mut world = World::default();
        for columns in [false, true, false] {
            prop_assert_eq!(state.core().passthrough(), !columns);
            world.trace.clear();
            for button in [ButtonState::Pressed, ButtonState::Released] {
                state = world.run(state, pad_button(ButtonName::RightStick, button));
            }
            prop_assert_eq!(world.trace.iter().any(|effect| matches!(effect, Effect::Apply(_))), columns);
            for button in [ButtonState::Pressed, ButtonState::Released] {
                state = world.run(state, pad_button(ButtonName::Guide, button));
            }
        }
    }

    #[test]
    fn passthrough_held_guide_opens_system_menu(mapping in arbitrary_mapping(), mut contexts in arbitrary_contexts()) {
        let context = tehuti_protocol::parse_context(&format!("app_id = 'org.example.Game'\n[buttons]\nguide = {mapping}\n[pad]\npassthrough = true")).unwrap();
        contexts.insert(0, context);
        let mut state = configured(contexts, "org.example.Game");
        let mut world = World::default();
        state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
        state = world.run(state, Input::Tick { elapsed: Duration::from_millis(500) });
        prop_assert!(state.core().menu().is_some());
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::Apply(_))));
        state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
        prop_assert!(state.core().menu().is_some());
        state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
        prop_assert!(state.core().menu().is_none());
        state = world.run(state, pad_button(ButtonName::Start, ButtonState::Pressed));
        let _state = world.run(state, Input::Tick { elapsed: Duration::from_secs(3) });
        prop_assert!(world.trace.contains(&Effect::Apply(Action::Quit)));
    }
}

proptest! {
    #[test]
    fn solo_view_hold_toggles_once_and_release_keeps_the_mode(extra_ms in 0u64..5000) {
        let mut world = World::default();
        let mut state = takeback_context("['select']");
        state = world.run(state, Input::Speech(SpeechInput::Available));
        for expected in [false, true] {
            state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
            prop_assert_eq!(state.core().passthrough(), !expected);
            state = world.run(state, Input::Tick { elapsed: Duration::from_millis(499) });
            prop_assert_eq!(state.core().passthrough(), !expected);
            state = world.run(state, Input::Tick { elapsed: Duration::from_millis(1) });
            prop_assert_eq!(state.core().passthrough(), expected);
            state = world.run(state, Input::Tick { elapsed: Duration::from_millis(extra_ms) });
            state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
            prop_assert_eq!(state.core().passthrough(), expected);
        }
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::SpeechCommand(_) | Effect::MouseMode(_))));
    }

    #[test]
    fn short_view_keeps_passthrough_and_defers_single_button_ptt(millis in 0u64..500) {
        let mut world = World::default();
        let mut state = takeback_context("['select']");
        state = world.run(state, Input::Speech(SpeechInput::Available));
        state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
        state = world.run(state, Input::Tick { elapsed: Duration::from_millis(millis) });
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::SpeechCommand(_))));
        state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
        prop_assert!(state.core().passthrough());
        let commands: Vec<_> = world.trace.iter().filter_map(|effect| if let Effect::SpeechCommand(command) = effect { Some(command.clone()) } else { None }).collect();
        prop_assert_eq!(commands, vec![SpeechEffect::Start { session: 0 }, SpeechEffect::Stop { session: 0, transcribe: true }]);
    }

    #[test]
    fn another_button_cancels_view_hold_and_focus_restores_context(reverse in any::<bool>()) {
        let mut world = World::default();
        let mut state = takeback_context("['select', 'left_bumper']");
        state = world.run(state, Input::Speech(SpeechInput::Available));
        let buttons = if reverse { [ButtonName::Select, ButtonName::LeftBumper] } else { [ButtonName::LeftBumper, ButtonName::Select] };
        for name in buttons {
            state = world.run(state, pad_button(name, ButtonState::Pressed));
        }
        state = world.run(state, Input::Tick { elapsed: Duration::from_secs(1) });
        prop_assert!(state.core().passthrough());
        prop_assert!(world.trace.contains(&Effect::SpeechCommand(SpeechEffect::Start { session: 0 })), "chord starts capture");
        for name in buttons {
            state = world.run(state, pad_button(name, ButtonState::Released));
        }
        state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
        state = world.run(state, Input::Tick { elapsed: Duration::from_millis(500) });
        prop_assert!(!state.core().passthrough());
        state = world.event(state, focus("org.example.Game"));
        prop_assert!(state.core().passthrough());
        state = world.run(state, Input::Tick { elapsed: Duration::from_secs(1) });
        prop_assert!(state.core().passthrough());
    }
}

#[test]
fn guide_hold_opens_and_closes_menu_in_passthrough() {
    let mut world = World::default();
    let mut state = takeback_context("['record']");
    state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(500),
        },
    );
    assert!(state.core().menu().is_some());
    state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
    state = world.run(state, pad_button(ButtonName::East, ButtonState::Pressed));
    assert!(state.core().menu().is_none());
    assert!(state.core().passthrough());
}

#[test]
fn takeback_survives_title_updates_and_short_view_taps_toggle_mouse() {
    let mut world = World::default();
    let mut state = takeback_context("['record']");
    state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(500),
        },
    );
    state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
    state = world.run(
        state,
        Input::FocusTitle {
            app_id: Some("org.example.Game".into()),
            title: "Playing".into(),
        },
    );
    assert!(!state.core().passthrough());
    for _tap in 0..2 {
        state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
        state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
    }
    assert!(world.trace.contains(&Effect::MouseMode(true)));
    state = world.run(state, Input::ControllerDisconnected);
    assert!(state.core().passthrough());
}

/// The input-settings effects in the trace, without the routine tick queries.
fn input_effects(world: &World) -> Vec<Effect> {
    world
        .trace
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                Effect::SettingsController(_)
                    | Effect::PersistControllerTalk(_, _)
                    | Effect::PersistControllerDeadzone(_, _)
                    | Effect::RecentreController(_)
                    | Effect::PersistController(_)
                    | Effect::SettingsMicrophone(_)
                    | Effect::SettingsSpeechEngine(_)
                    | Effect::SettingsSpeechLocation(_)
                    | Effect::SettingsControllerEnabled { .. }
                    | Effect::SettingsMicrophoneEnabled { .. }
            )
        })
        .cloned()
        .collect()
}

fn open_input(world: &mut World) -> State {
    let state = world.run(
        State::default(),
        Input::Controllers(vec!["Wireless Controller".into(), "Xbox Controller".into()]),
    );
    let state = settings_event(
        world,
        state,
        Event::Speech {
            text: Text::new("Pop the hood.".into()).unwrap(),
        },
    );
    let state = settings_button(world, state, ButtonName::DpadDown);
    assert_eq!(state.settings().category, Category::Input);
    let state = settings_button(world, state, ButtonName::South);
    assert_eq!(state.settings().page, Page::Input);
    state
}

fn microphone(name: &str, description: &str) -> Microphone {
    Microphone {
        name: name.into(),
        description: description.into(),
        relay: None,
    }
}

fn say(world: &mut World, state: State, phrase: &str) -> State {
    settings_event(
        world,
        state,
        Event::Speech {
            text: Text::new(phrase.into()).unwrap(),
        },
    )
}

#[test]
fn the_input_page_draws_and_navigates_while_the_microphone_listing_never_replies() {
    let mut world = World::default();
    let mut state = open_input(&mut world);
    assert!(world.trace.contains(&Effect::ListMicrophones));
    assert_eq!(state.settings().input.rows(), [2, 7, 2, 3, 0, 0, 1]);
    for button in [
        ButtonName::DpadRight,
        ButtonName::DpadDown,
        ButtonName::DpadRight,
        ButtonName::DpadDown,
        ButtonName::DpadRight,
        ButtonName::DpadLeft,
    ] {
        state = settings_button(&mut world, state, button);
    }
    assert_eq!(
        state.settings().input.focus,
        crate::tiles::Focus { row: 2, col: 0 }
    );
    assert_eq!(state.settings().page, Page::Input);
}

#[test]
fn one_right_reaches_the_next_controller_without_changing_anything() {
    let mut world = World::default();
    let state = open_input(&mut world);
    assert_eq!(
        state.settings().input.focus,
        crate::tiles::Focus { row: 0, col: 0 }
    );
    world.trace.clear();
    let state = settings_button(&mut world, state, ButtonName::DpadRight);
    assert_eq!(
        state.settings().input.focus,
        crate::tiles::Focus { row: 0, col: 1 }
    );
    assert_eq!(
        state
            .settings()
            .input
            .focused_controller()
            .map(|pad| pad.name.as_str()),
        Some("Xbox Controller")
    );
    assert_eq!(input_effects(&world), Vec::<Effect>::new());
    assert_eq!(
        state.settings().input.disabled_controllers(),
        Vec::<String>::new()
    );
}

proptest! {
    #[test]
    fn moving_through_input_tiles_never_changes_a_setting(
        pads in 0_usize..5,
        microphones in 0_usize..4,
        moves in prop::collection::vec(0_u8..4, 0..40),
    ) {
        let mut world = World::default();
        let state = world.run(
            State::default(),
            Input::Controllers((0..pads).map(|index| ControllerInfo::from(format!("Pad {index}"))).collect()),
        );
        let state = world.run(
            state,
            Input::Microphones((0..microphones).map(|index| microphone(&format!("mic{index}"), &format!("Mic {index}"))).collect()),
        );
        let state = settings_event(&mut world, state, Event::Speech { text: Text::new("Pop the hood.".into()).unwrap() });
        let state = settings_button(&mut world, state, ButtonName::DpadDown);
        let mut state = settings_button(&mut world, state, ButtonName::South);
        prop_assert_eq!(state.settings().page, Page::Input);
        world.trace.clear();
        for direction in moves {
            let button = [ButtonName::DpadUp, ButtonName::DpadDown, ButtonName::DpadLeft, ButtonName::DpadRight][usize::from(direction)];
            state = settings_button(&mut world, state, button);
            let input = &state.settings().input;
            let rows = input.rows();
            prop_assert!(input.focus.row < rows.len() && input.focus.col < rows[input.focus.row], "focus is on a tile");
        }
        prop_assert_eq!(input_effects(&world), Vec::<Effect>::new());
        prop_assert!(state.settings().input.disabled_controllers().is_empty());
        prop_assert_eq!(&state.settings().input.microphone, &MicrophoneChoice::All);
    }
}

#[test]
fn confirming_a_controller_tile_toggles_that_controller() {
    let mut world = World::default();
    let state = open_input(&mut world);
    let state = settings_button(&mut world, state, ButtonName::DpadRight);
    world.trace.clear();
    let state = settings_button(&mut world, state, ButtonName::South);
    assert_eq!(
        input_effects(&world),
        vec![Effect::SettingsControllerEnabled {
            name: "Xbox Controller".into(),
            enabled: false
        }]
    );
    assert!(!state.settings().input.controller_enabled("Xbox Controller"));
    assert!(state.settings().input.controller_enabled("Wireless Controller"));
    world.trace.clear();
    let state = settings_button(&mut world, state, ButtonName::South);
    assert_eq!(
        input_effects(&world),
        vec![Effect::SettingsControllerEnabled {
            name: "Xbox Controller".into(),
            enabled: true
        }]
    );
    assert!(state.settings().input.controller_enabled("Xbox Controller"));
}

#[test]
fn disabling_the_controller_in_use_takes_a_second_confirm() {
    let mut world = World::default();
    let state = open_input(&mut world);
    let state = world.run(state, Input::ActiveController("Wireless Controller".into()));
    world.trace.clear();
    let state = settings_button(&mut world, state, ButtonName::South);
    assert_eq!(
        input_effects(&world),
        Vec::<Effect>::new(),
        "the first confirm only asks"
    );
    assert!(state.settings().input.controller_enabled("Wireless Controller"));
    assert_eq!(
        settings_hints(&state),
        ["A", "Disable the pad in use", "B", "Keep it"]
    );
    let state = settings_button(&mut world, state, ButtonName::South);
    assert_eq!(
        input_effects(&world),
        vec![Effect::SettingsControllerEnabled {
            name: "Wireless Controller".into(),
            enabled: false
        }]
    );
    assert!(!state.settings().input.controller_enabled("Wireless Controller"));
}

#[test]
fn moving_or_backing_out_cancels_the_in_use_confirm_without_leaving_the_page() {
    for cancel in [ButtonName::DpadRight, ButtonName::East] {
        let mut world = World::default();
        let state = open_input(&mut world);
        let state = world.run(state, Input::ActiveController("Wireless Controller".into()));
        let state = settings_button(&mut world, state, ButtonName::South);
        let state = settings_button(&mut world, state, cancel);
        assert_eq!(state.settings().input.pending_disable, None);
        assert_eq!(state.settings().page, Page::Input);
        world.trace.clear();
        let state = settings_button(&mut world, state, ButtonName::South);
        let moved = cancel == ButtonName::DpadRight;
        let expected = if moved {
            "Xbox Controller"
        } else {
            "Wireless Controller"
        };
        assert_eq!(
            state
                .settings()
                .input
                .focused_controller()
                .map(|pad| pad.name.as_str()),
            Some(expected)
        );
        if moved {
            assert_eq!(input_effects(&world).len(), 1, "the other pad toggles at once");
        } else {
            assert_eq!(
                input_effects(&world),
                Vec::<Effect>::new(),
                "a fresh confirm asks again"
            );
        }
    }
}

#[test]
fn a_controller_name_is_a_voice_destination_for_on_and_off() {
    let mut world = World::default();
    let state = open_input(&mut world);
    let state = world.run(state, Input::ActiveController("Wireless Controller".into()));
    world.trace.clear();
    let state = say(&mut world, state, "Xbox controller off.");
    assert_eq!(
        input_effects(&world),
        vec![Effect::SettingsControllerEnabled {
            name: "Xbox Controller".into(),
            enabled: false
        }]
    );
    world.trace.clear();
    let state = say(&mut world, state, "xbox controller on");
    assert_eq!(
        input_effects(&world),
        vec![Effect::SettingsControllerEnabled {
            name: "Xbox Controller".into(),
            enabled: true
        }]
    );
    world.trace.clear();
    let state = say(&mut world, state, "wireless controller off");
    assert_eq!(
        input_effects(&world),
        vec![Effect::SettingsControllerEnabled {
            name: "Wireless Controller".into(),
            enabled: false
        }],
        "voice disables the pad in use without asking"
    );
    world.trace.clear();
    let _state = say(&mut world, state, "nothing here off");
    assert_eq!(input_effects(&world), Vec::<Effect>::new());
}

#[test]
fn a_microphone_is_chosen_by_its_tile_or_its_voice_destination() {
    let mut world = World::default();
    let state = open_input(&mut world);
    let state = world.run(
        state,
        Input::Microphones(vec![microphone("alsa_input.analog", "Built-in Audio")]),
    );
    let state = settings_button(&mut world, state, ButtonName::DpadDown);
    let state = settings_button(&mut world, state, ButtonName::DpadDown);
    let state = settings_button(&mut world, state, ButtonName::DpadRight);
    let state = settings_button(&mut world, state, ButtonName::DpadRight);
    world.trace.clear();
    let state = settings_button(&mut world, state, ButtonName::South);
    assert_eq!(
        input_effects(&world),
        vec![Effect::SettingsMicrophone(MicrophoneChoice::Named(
            "alsa_input.analog".into()
        ))]
    );
    world.trace.clear();
    let state = say(&mut world, state, "built-in audio off");
    assert_eq!(
        input_effects(&world),
        vec![
            Effect::SettingsMicrophoneEnabled {
                name: "alsa_input.analog".into(),
                enabled: false
            },
            Effect::SettingsMicrophone(MicrophoneChoice::All)
        ]
    );
    world.trace.clear();
    let state = say(&mut world, state, "Built-in Audio on");
    assert_eq!(
        input_effects(&world),
        vec![
            Effect::SettingsMicrophoneEnabled {
                name: "alsa_input.analog".into(),
                enabled: true
            },
            Effect::SettingsMicrophone(MicrophoneChoice::Named("alsa_input.analog".into()))
        ]
    );
    assert_eq!(state.settings().page, Page::Input);
}

#[test]
fn voice_destinations_belong_to_the_open_input_page() {
    let mut world = World::default();
    let state = world.run(State::default(), Input::Controllers(vec!["Elite".into()]));
    world.trace.clear();
    let _state = say(&mut world, state, "elite off");
    assert_eq!(input_effects(&world), Vec::<Effect>::new());
}

proptest! {
    #[test]
    fn late_tiles_join_the_row_end_and_never_move_the_focused_tile(
        first in prop::collection::btree_set(0_u8..20, 1..6),
        late in prop::collection::btree_set(20_u8..40, 1..6),
        focus_col in 0_usize..8,
    ) {
        let mut world = World::default();
        let state = open_input(&mut world);
        let named = |index: &u8| microphone(&format!("mic{index}"), &format!("Mic {index}"));
        let known: Vec<Microphone> = first.iter().map(named).collect();
        let mut state = world.run(state, Input::Microphones(known.clone()));
        state = settings_button(&mut world, state, ButtonName::DpadDown);
        state = settings_button(&mut world, state, ButtonName::DpadDown);
        let options = state.settings().input.microphone_options().len();
        for _ in 0..focus_col.min(options.saturating_sub(1)) {
            state = settings_button(&mut world, state, ButtonName::DpadRight);
        }
        let before_focus = state.settings().input.focused_microphone();
        let before: Vec<MicrophoneChoice> = state.settings().input.microphone_options();
        // The source answers again, later, listing the newcomers first.
        let mut answer: Vec<Microphone> = late.iter().map(named).collect();
        answer.extend(known);
        let state = world.run(state, Input::Microphones(answer));
        prop_assert_eq!(state.settings().input.focused_microphone(), before_focus, "focus stays on the same tile");
        let after = state.settings().input.microphone_options();
        prop_assert_eq!(&after[..before.len()], &before[..], "known tiles keep their places");
        prop_assert_eq!(after.len(), before.len().saturating_add(late.len()), "newcomers follow at the end");
        prop_assert_eq!(&state.settings().input.microphone, &MicrophoneChoice::All);
    }

    #[test]
    fn a_late_controller_joins_the_end_of_the_row_without_moving_focus(extra in 1_usize..4) {
        let mut world = World::default();
        let state = open_input(&mut world);
        let state = settings_button(&mut world, state, ButtonName::DpadRight);
        let mut pads: Vec<ControllerInfo> = (0..extra).map(|index| ControllerInfo::from(format!("Late {index}"))).collect();
        pads.extend(["Wireless Controller", "Xbox Controller"].map(ControllerInfo::from));
        let state = world.run(state, Input::Controllers(pads));
        prop_assert_eq!(state.settings().input.focused_controller().map(|pad| pad.name.as_str()), Some("Xbox Controller"));
        prop_assert_eq!(state.settings().input.controllers.len(), extra.saturating_add(2));
        prop_assert_eq!(state.settings().input.controllers[0].name.as_str(), "Wireless Controller");
    }
}

#[test]
fn a_same_model_pad_arriving_first_in_path_order_keeps_tiles_and_focus_by_stable_key() {
    let mut world = World::default();
    let state = open_input(&mut world);
    let pad = |key: &str, number: usize| ControllerInfo {
        name: "Xbox Controller".into(),
        key: key.into(),
        label: format!("XBOX CONTROLLER #{number}"),
        controls: None,
        origin: crate::dispatch::Origin::Usb,
    };
    let state = world.run(state, Input::Controllers(vec![pad("old-a", 1), pad("old-b", 2)]));
    let state = settings_button(&mut world, state, ButtonName::DpadRight);
    assert_eq!(
        state
            .settings()
            .input
            .focused_controller()
            .map(|tile| tile.key.as_str()),
        Some("old-b")
    );
    // The newcomer's node sorts first, so every label shifts by one.
    let state = world.run(
        state,
        Input::Controllers(vec![pad("new", 1), pad("old-a", 2), pad("old-b", 3)]),
    );
    let keys: Vec<_> = state
        .settings()
        .input
        .controllers
        .iter()
        .map(|tile| tile.key.as_str())
        .collect();
    assert_eq!(keys, ["old-a", "old-b", "new"]);
    assert_eq!(
        state
            .settings()
            .input
            .focused_controller()
            .map(|tile| tile.key.as_str()),
        Some("old-b")
    );
}

fn press_all(world: &mut World, state: State, buttons: &[ButtonName]) -> State {
    buttons
        .iter()
        .fold(state, |current, button| settings_button(world, current, *button))
}

#[test]
fn push_to_talk_is_set_in_each_controllers_own_row() {
    use ButtonName::{DpadDown, DpadRight, DpadUp, South};
    let mut world = World::default();
    let state = open_input(&mut world);
    // Down from the first pad opens its row: ENABLED, then CONTEXT, SHARE, MENU.
    let state = press_all(&mut world, state, &[DpadDown]);
    assert_eq!(
        state.settings().input.focus,
        crate::tiles::Focus { row: 1, col: 0 }
    );
    let state = press_all(&mut world, state, &[DpadRight, DpadRight, DpadRight]);
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::PersistControllerTalk(_, _))),
        "moving saves nothing"
    );
    let state = press_all(&mut world, state, &[South]);
    assert!(world.trace.contains(&Effect::PersistControllerTalk(
        "Wireless Controller".into(),
        Some(ButtonName::Start)
    )));
    // Up returns to that pad; the next pad has its own row.
    let state = press_all(&mut world, state, &[DpadUp, DpadRight, DpadDown]);
    assert_eq!(
        state.settings().input.focus,
        crate::tiles::Focus { row: 1, col: 0 }
    );
    let _state = press_all(&mut world, state, &[DpadRight, DpadRight, South]);
    assert!(world.trace.contains(&Effect::PersistControllerTalk(
        "Xbox Controller".into(),
        Some(ButtonName::Record)
    )));
}

#[test]
fn the_deadzone_tile_steps_the_open_pads_deadzone_and_wraps() {
    use ButtonName::{DpadDown, DpadRight, South};
    let mut world = World::default();
    let state = open_input(&mut world);
    assert_eq!(state.settings().input.deadzone("Wireless Controller"), 150);
    let mut state = press_all(
        &mut world,
        state,
        &[DpadDown, DpadRight, DpadRight, DpadRight, DpadRight, DpadRight],
    );
    assert_eq!(
        state.settings().input.focus,
        crate::tiles::Focus { row: 1, col: 5 }
    );
    for expected in [200, 250, 300, 350, 0, 50] {
        state = press_all(&mut world, state, &[South]);
        assert_eq!(state.settings().input.deadzone("Wireless Controller"), expected);
        assert!(world.trace.contains(&Effect::PersistControllerDeadzone(
            "Wireless Controller".into(),
            expected
        )));
    }
    assert_eq!(
        state.settings().input.deadzone("Xbox Controller"),
        150,
        "the other pad keeps the default"
    );
}

#[test]
fn the_recentre_tile_asks_for_a_measurement_and_a_saved_rest_is_restored() {
    use ButtonName::{DpadDown, DpadRight, South};
    let mut world = World::default();
    let state = open_input(&mut world);
    let state = press_all(
        &mut world,
        state,
        &[
            DpadDown, DpadRight, DpadRight, DpadRight, DpadRight, DpadRight, DpadRight,
        ],
    );
    assert_eq!(
        state.settings().input.focus,
        crate::tiles::Focus { row: 1, col: 6 }
    );
    let state = press_all(&mut world, state, &[South]);
    assert!(
        world
            .trace
            .contains(&Effect::RecentreController("Wireless Controller".into()))
    );
    let state = world.run(
        state,
        Input::ControllerRecentres(std::collections::BTreeMap::from([(
            "Wireless Controller".to_owned(),
            [-104, 238, 0, 0],
        )])),
    );
    assert_eq!(
        state
            .settings()
            .input
            .controller_recentres
            .get("Wireless Controller"),
        Some(&[-104, 238, 0, 0])
    );
}

#[test]
fn a_saved_deadzone_is_restored_and_a_value_off_the_steps_moves_up() {
    let mut world = World::default();
    let state = open_input(&mut world);
    let state = world.run(
        state,
        Input::ControllerDeadzones(std::collections::BTreeMap::from([(
            "Xbox Controller".to_owned(),
            120,
        )])),
    );
    assert_eq!(state.settings().input.deadzone("Xbox Controller"), 120);
    assert_eq!(state.settings().input.next_deadzone("Xbox Controller"), 150);
}

proptest! {
    #[test]
    fn stepping_the_deadzone_always_lands_on_a_step(saved in 0_u16..500, presses in 1_usize..12) {
        let mut input = InputSettings::default();
        let _previous = input.controller_deadzones.insert("Pad".into(), saved);
        for _ in 0..presses {
            let next = input.next_deadzone("Pad");
            prop_assert!(crate::dispatch::DEADZONE_STEPS.contains(&next));
            let _replaced = input.controller_deadzones.insert("Pad".into(), next);
        }
    }
}

#[test]
fn push_to_talk_follows_the_pad_in_use_and_context_restores_the_default() {
    use ButtonName::{DpadDown, DpadLeft, DpadRight, DpadUp, South};
    let mut world = World::default();
    let state = open_input(&mut world);
    let state = press_all(
        &mut world,
        state,
        &[DpadDown, DpadRight, DpadRight, DpadRight, South],
    );
    let state = press_all(
        &mut world,
        state,
        &[DpadUp, DpadRight, DpadDown, DpadRight, DpadRight, South],
    );
    let mut state = world.run(state, Input::ActiveController("Wireless Controller".into()));
    assert!(state.core().push_to_talk(ButtonName::Start));
    assert!(!state.core().push_to_talk(ButtonName::Record));
    state = world.run(state, Input::ActiveController("Xbox Controller".into()));
    assert!(state.core().push_to_talk(ButtonName::Record));
    assert!(!state.core().push_to_talk(ButtonName::Start));
    // CONTEXT on the first pad restores the context default.
    let state = press_all(&mut world, state, &[DpadUp, DpadLeft, DpadDown, DpadRight, South]);
    let state = world.run(state, Input::ActiveController("Wireless Controller".into()));
    assert!(!state.core().push_to_talk(ButtonName::Start));
    assert!(state.core().push_to_talk(ButtonName::Record));
}

fn hold_guide(world: &mut World, mut state: State) -> State {
    state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
    state = world.run(
        state,
        Input::Tick {
            elapsed: crate::GUIDE_TAP_WINDOW,
        },
    );
    world.run(state, pad_button(ButtonName::Guide, ButtonState::Released))
}

fn held_emulator(world: &mut World) -> State {
    let context = tehuti_protocol::parse_context(
        "app_id = 'org.example.Emulator'\n[buttons]\nsouth = { key = 'x', hold = true }\neast = { key = 'z' }",
    )
    .unwrap();
    let state = configured(vec![context], "org.example.Emulator");
    let state = world.run(state, pad_button(ButtonName::South, ButtonState::Pressed));
    assert_eq!(held_key_effects(world), vec![Action::KeyDown { key: KeyName::X }]);
    world.trace.clear();
    state
}

fn held_key_effects(world: &World) -> Vec<Action> {
    world
        .trace
        .iter()
        .filter_map(|effect| {
            if let Effect::Apply(action @ (Action::KeyDown { .. } | Action::KeyUp { .. })) = effect {
                Some(action.clone())
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn a_focus_change_releases_a_held_key_and_the_later_release_sends_nothing() {
    let mut world = World::default();
    let state = held_emulator(&mut world);
    let state = world.event(state, focus("other"));
    assert_eq!(held_key_effects(&world), vec![Action::KeyUp { key: KeyName::X }]);
    world.trace.clear();
    let _state = world.run(state, pad_button(ButtonName::South, ButtonState::Released));
    assert_eq!(held_key_effects(&world), Vec::new());
}

#[test]
fn a_title_change_keeps_a_held_key_down() {
    let mut world = World::default();
    let state = held_emulator(&mut world);
    let state = world.run(
        state,
        Input::FocusTitle {
            app_id: Some("org.example.Emulator".into()),
            title: "Level 2".into(),
        },
    );
    assert_eq!(held_key_effects(&world), Vec::new());
    let _state = world.run(state, pad_button(ButtonName::South, ButtonState::Released));
    assert_eq!(held_key_effects(&world), vec![Action::KeyUp { key: KeyName::X }]);
}

#[test]
fn a_controller_disconnect_releases_a_held_key() {
    let mut world = World::default();
    let state = held_emulator(&mut world);
    let _state = world.run(state, Input::ControllerDisconnected);
    assert_eq!(held_key_effects(&world), vec![Action::KeyUp { key: KeyName::X }]);
}

#[test]
fn opening_the_system_menu_releases_a_held_key() {
    let mut world = World::default();
    let state = held_emulator(&mut world);
    let state = hold_guide(&mut world, state);
    assert!(state.core().menu().is_some());
    assert_eq!(held_key_effects(&world), vec![Action::KeyUp { key: KeyName::X }]);
}

#[test]
fn opening_the_keyboard_lifts_the_held_key_before_its_release() {
    let mut world = World::default();
    let state = held_emulator(&mut world);
    let state = with_open_keyboard(&mut world, state);
    assert_eq!(held_key_effects(&world), vec![Action::KeyUp { key: KeyName::X }]);
    world.trace.clear();
    let _state = world.run(state, pad_button(ButtonName::South, ButtonState::Released));
    assert_eq!(held_key_effects(&world), Vec::new());
}

proptest! {
    #[test]
    fn held_keys_balance_and_none_outlives_its_buttons(
        holds in prop::collection::hash_map(
            prop::sample::select(vec!["south", "east", "north", "west", "dpad_up", "left_bumper"]),
            prop::sample::select(vec!["x", "z", "up"]),
            0..6,
        ),
        inputs in prop::collection::vec(prop_oneof![
            8 => every_button().prop_map(|event| Input::Event { event, elapsed: Duration::from_millis(16) }),
            1 => Just(speech_event("keyboard")),
            1 => Just(Input::ControllerDisconnected),
            1 => prop::sample::select(vec!["org.example.Emulator", "other"]).prop_map(|app| Input::Event { event: focus(app), elapsed: Duration::ZERO }),
            1 => (0_u64..1000).prop_map(|millis| Input::Tick { elapsed: Duration::from_millis(millis) }),
        ], 0..60),
    ) {
        let mut source = String::from("app_id = 'org.example.Emulator'\n[buttons]\n");
        for (button, key) in &holds {
            writeln!(source, "{button} = {{ key = '{key}', hold = true }}").unwrap();
        }
        let context = tehuti_protocol::parse_context(&source).unwrap();
        let mut world = World::default();
        let mut state = configured(vec![context], "org.example.Emulator");
        for input in inputs {
            state = world.run(state, input);
        }
        for event in every_button_release() {
            state = world.run(state, Input::Event { event, elapsed: Duration::ZERO });
        }
        let mut down: Vec<KeyName> = Vec::new();
        for action in held_key_effects(&world) {
            if let Action::KeyDown { key } = action {
                prop_assert!(!down.contains(&key), "a held key goes down once");
                down.push(key);
            } else if let Action::KeyUp { key } = action {
                prop_assert!(down.contains(&key), "only a held key goes up");
                down.retain(|held| *held != key);
            }
        }
        prop_assert_eq!(down, Vec::new(), "releasing every button lifts every held key");
    }
}

fn every_button_release() -> Vec<Event> {
    [
        ButtonName::South,
        ButtonName::East,
        ButtonName::North,
        ButtonName::West,
        ButtonName::DpadUp,
        ButtonName::LeftBumper,
    ]
    .into_iter()
    .map(|name| Event::Button {
        name,
        state: ButtonState::Released,
    })
    .collect()
}

fn hold_view(world: &mut World, mut state: State) -> State {
    state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(600),
        },
    );
    world.run(state, pad_button(ButtonName::Select, ButtonState::Released))
}

#[test]
fn held_keys_follow_the_pad_through_a_view_takeback() {
    let context = tehuti_protocol::parse_context(
        "app_id = 'org.example.Game'\n[buttons]\nsouth = { key = 'x', hold = true }\n[pad]\npassthrough = true",
    )
    .unwrap();
    let mut world = World::default();
    let mut state = configured(vec![context], "org.example.Game");
    state = world.run(state, pad_button(ButtonName::South, ButtonState::Pressed));
    state = world.run(state, pad_button(ButtonName::South, ButtonState::Released));
    assert_eq!(held_key_effects(&world), Vec::new(), "passthrough holds nothing");
    state = hold_view(&mut world, state);
    assert!(!state.core().passthrough());
    state = world.run(state, pad_button(ButtonName::South, ButtonState::Pressed));
    assert_eq!(
        held_key_effects(&world),
        vec![Action::KeyDown { key: KeyName::X }]
    );
    state = world.run(state, pad_button(ButtonName::South, ButtonState::Released));
    assert_eq!(
        held_key_effects(&world),
        vec![
            Action::KeyDown { key: KeyName::X },
            Action::KeyUp { key: KeyName::X }
        ]
    );
    world.trace.clear();
    state = hold_view(&mut world, state);
    assert!(state.core().passthrough());
    let _state = world.run(state, pad_button(ButtonName::South, ButtonState::Pressed));
    assert_eq!(
        held_key_effects(&world),
        Vec::new(),
        "the pad is the application's again"
    );
}

#[test]
fn holding_guide_opens_the_menu_whatever_a_context_maps_on_guide() {
    for mapping in ["{ key = 'x' }", "{ key = 'x', hold = true }"] {
        for passthrough in [false, true] {
            for held_for in [crate::GUIDE_TAP_WINDOW, Duration::from_secs(3)] {
                let context = tehuti_protocol::parse_context(&format!(
                    "app_id = 'org.example.Emulator'\n[buttons]\nguide = {mapping}\n[pad]\npassthrough = {passthrough}"
                ))
                .unwrap();
                let mut world = World::default();
                let mut state = configured(vec![context], "org.example.Emulator");
                state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
                state = world.run(state, Input::Tick { elapsed: held_for });
                state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
                assert!(
                    state.core().menu().is_some(),
                    "{mapping}, passthrough {passthrough}, {held_for:?}"
                );
                assert!(
                    !world.trace.iter().any(|effect| matches!(
                        effect,
                        Effect::Apply(Action::Key { .. } | Action::KeyDown { .. } | Action::KeyUp { .. })
                    )),
                    "the Guide mapping never fires: {mapping}, passthrough {passthrough}"
                );
            }
        }
    }
}

#[test]
fn tab_phrases_dictate_while_the_keyboard_is_open() {
    let global =
        tehuti_protocol::parse_context(include_str!("../../../../examples/global/context.toml")).unwrap();
    let mut world = World::default();
    let state = configured(vec![global], "org.example.Editor");
    let mut state = with_open_keyboard(&mut world, state);
    world.trace.clear();
    for phrase in ["tab left", "tab right"] {
        state = world.run(state, speech_event(phrase));
    }
    assert_eq!(state.keyboard().draft(), "tab left tab right");
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::Apply(_)))
    );
}

#[test]
fn menu_with_an_empty_draft_presses_only_enter_and_stays_open() {
    let mut world = World::default();
    let state = with_open_keyboard(&mut world, State::default());
    world.trace.clear();
    let state = tap_button(&mut world, state, ButtonName::Start);
    assert!(state.keyboard().is_open());
    assert_eq!(
        world
            .trace
            .iter()
            .filter(|effect| matches!(effect, Effect::Apply(_) | Effect::Chord(_)))
            .collect::<Vec<_>>(),
        vec![&Effect::Chord(crate::keyboard::Chord {
            key: crate::keyboard::ChordKey::Named(KeyName::Enter),
            modifiers: crate::keyboard::Modifiers::default(),
        })]
    );
}

proptest! {
    #[test]
    fn a_different_text_field_clears_even_a_retained_draft(
        global in any::<bool>(),
        closed in any::<bool>(),
        text in "[a-zé]{1,80}",
    ) {
        let context = tehuti_protocol::parse_context(&format!(
            "app_id = '{}'\n[buttons]\n[keyboard]\nkeep_draft = true",
            if global { "*" } else { "editor" },
        )).unwrap();
        let mut world = World::default();
        let mut state = configured(vec![context], "editor");
        let field = |changed| Input::TextField {
            active: true,
            changed,
            kind: crate::keyboard::FieldKind::Normal,
        };
        state = world.run(state, field(true));
        state = with_open_keyboard(&mut world, state);
        state = world.run(state, speech_event(&text));
        if closed {
            state = tap_button(&mut world, state, ButtonName::East);
            prop_assert!(!state.keyboard().is_open());
        }
        state = world.run(state, field(false));
        prop_assert_eq!(state.keyboard().draft(), text.as_str());
        state = world.run(state, field(true));
        prop_assert_eq!(state.keyboard().draft(), "");
        if !state.keyboard().is_open() {
            state = with_open_keyboard(&mut world, state);
        }
        prop_assert_eq!(state.keyboard().draft(), "");
    }

    #[test]
    fn closing_keeps_the_draft_only_when_the_context_opts_in(
        global in prop::option::of(any::<bool>()),
        local in prop::option::of(any::<bool>()),
        text in "[a-zé]{1,80}",
    ) {
        let context = |app: &str, keep: Option<bool>| {
            let option = keep.map_or_else(String::new, |keep| format!("keep_draft = {keep}"));
            tehuti_protocol::parse_context(&format!("app_id = '{app}'\n[buttons]\n[keyboard]\n{option}")).unwrap()
        };
        let mut world = World::default();
        let state = configured(vec![context("*", global), context("editor", local)], "editor");
        let state = with_open_keyboard(&mut world, state);
        let state = world.run(state, speech_event(&text));
        let state = tap_button(&mut world, state, ButtonName::East);
        prop_assert!(!state.keyboard().is_open());
        let expected = if local.or(global).unwrap_or(false) { text.as_str() } else { "" };
        prop_assert_eq!(state.keyboard().draft(), expected);
        let state = with_open_keyboard(&mut world, state);
        prop_assert_eq!(state.keyboard().draft(), expected);
        let state = tap_button(&mut world, state, ButtonName::North);
        prop_assert_eq!(state.keyboard().draft(), format!("{expected} "));
    }
}

#[test]
fn left_stick_moves_the_draft_caret_between_lines() {
    let mut world = World::default();
    let state = with_open_keyboard(&mut world, State::default());
    let state = world.run(state, speech_event("alpha\nbéta\nend"));
    let highlight = state.keyboard().highlight();
    let state = world.run(
        state,
        Input::Sticks(Sticks {
            left: (0, -1000),
            right: (0, 0),
        }),
    );
    assert_eq!(state.keyboard().caret(), 10);
    assert_eq!(state.keyboard().picked_word(), None);
    assert_eq!(state.keyboard().highlight(), highlight);
    let state = world.run(state, Input::Sticks(Sticks::default()));
    let state = world.run(
        state,
        Input::Sticks(Sticks {
            left: (0, 1000),
            right: (0, 0),
        }),
    );
    assert_eq!(state.keyboard().caret(), 15);
    assert_eq!(state.keyboard().draft(), "alpha\nbéta\nend");
}

fn dpad_hold_first_move_ms(toml: &str) -> Option<u64> {
    let context = tehuti_protocol::parse_context(toml).unwrap();
    let mut world = World::default();
    let state = with_open_keyboard(&mut world, configured(vec![context], "editor"));
    let start = state.keyboard().highlight();
    let mut state = world.run(state, pad_button(ButtonName::DpadRight, ButtonState::Pressed));
    let pressed = state.keyboard().highlight();
    assert_ne!(pressed, start, "the press itself moves one key");
    for now in 1..=2000_u64 {
        state = world.run(
            state,
            Input::Tick {
                elapsed: Duration::from_millis(1),
            },
        );
        if state.keyboard().highlight() != pressed {
            return Some(now);
        }
    }
    None
}

#[test]
fn keyboard_repeat_delay_comes_from_the_context_and_reloads() {
    let plain = "app_id = 'editor'\n[buttons]\n[keyboard]\n";
    assert_eq!(dpad_hold_first_move_ms(plain), Some(300));
    let slow = "app_id = 'editor'\n[buttons]\n[keyboard]\nrepeat_delay_ms = 700\n";
    assert_eq!(dpad_hold_first_move_ms(slow), Some(700));

    let mut world = World::default();
    let mut state = with_open_keyboard(&mut world, configured(Vec::new(), "editor"));
    state
        .core_mut()
        .replace_contexts(vec![tehuti_protocol::parse_context(slow).unwrap()]);
    state = world.run(state, pad_button(ButtonName::DpadRight, ButtonState::Pressed));
    let pressed = state.keyboard().highlight();
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(600),
        },
    );
    assert_eq!(
        state.keyboard().highlight(),
        pressed,
        "reloaded delay applies to the next hold"
    );
}

#[test]
fn keyboard_repeat_rates_come_from_the_context() {
    let fast = "app_id = 'editor'\n[buttons]\n[keyboard]\nrepeat_delay_ms = 100\nrepeat_rate = 20\nrepeat_max_rate = 20\n";
    let context = tehuti_protocol::parse_context(fast).unwrap();
    let mut world = World::default();
    let state = with_open_keyboard(&mut world, configured(vec![context], "editor"));
    let mut state = world.run(state, pad_button(ButtonName::DpadRight, ButtonState::Pressed));
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(100),
        },
    );
    let first = state.keyboard().highlight();
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(49),
        },
    );
    assert_eq!(state.keyboard().highlight(), first);
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(1),
        },
    );
    assert_ne!(
        state.keyboard().highlight(),
        first,
        "20 keys a second repeats every 50 ms"
    );
}

#[test]
fn keyboard_repeat_rates_must_be_positive() {
    let good = "app_id = 'editor'\n[buttons]\n[keyboard]\nrepeat_rate = 5\nrepeat_max_rate = 1000\nrepeat_ramp_ms = 1\n";
    assert!(tehuti_protocol::parse_context(good).is_ok());
    for bad in ["repeat_rate = 0", "repeat_max_rate = 0", "repeat_ramp_ms = 0"] {
        let toml = format!("app_id = 'editor'\n[buttons]\n[keyboard]\n{bad}\n");
        assert!(
            tehuti_protocol::parse_context(&toml).is_err(),
            "{bad} must be rejected"
        );
    }
}

fn word_picks_held(toml: &str, depth: i16) -> usize {
    let context = tehuti_protocol::parse_context(toml).unwrap();
    let mut world = World::default();
    let state = with_open_keyboard(&mut world, configured(vec![context], "editor"));
    let mut state = world.run(state, speech_event(&"word ".repeat(150)));
    let held = Input::Sticks(Sticks {
        left: (depth.saturating_neg(), 0),
        right: (0, 0),
    });
    state = world.run(state, held);
    let mut picks = 0_usize;
    let mut previous = state.keyboard().picked_word();
    for _ in 0..2000 {
        state = world.run(
            state,
            Input::Tick {
                elapsed: Duration::from_millis(1),
            },
        );
        if state.keyboard().picked_word() != previous {
            picks = picks.saturating_add(1);
            previous = state.keyboard().picked_word();
        }
    }
    picks
}

#[test]
fn word_picking_speeds_come_from_the_context() {
    let plain = "app_id = 'editor'\n[buttons]\n[keyboard]\n";
    let slow = format!("{plain}word_max_rate = 3\n");
    let fast = format!("{plain}word_max_rate = 40\nword_repeat_delay_ms = 100\n");
    let defaults = word_picks_held(plain, 1000);
    assert!(defaults >= 10, "default full push picked {defaults}");
    assert!(word_picks_held(&slow, 1000) < defaults);
    assert!(word_picks_held(&fast, 1000) > defaults);
    let never = format!("{plain}word_repeat_from = 1000\nword_max_rate = 40\n");
    assert!(
        word_picks_held(&never, 900) <= 1,
        "below word_repeat_from a push steps one word"
    );
}

#[test]
fn word_picking_speeds_reload_with_the_contexts() {
    let mut world = World::default();
    let mut state = with_open_keyboard(&mut world, configured(Vec::new(), "editor"));
    let context = tehuti_protocol::parse_context(
        "app_id = 'editor'\n[buttons]\n[keyboard]\nword_repeat_delay_ms = 5000\n",
    )
    .unwrap();
    state.core_mut().replace_contexts(vec![context]);
    state = world.run(state, speech_event(&"word ".repeat(50)));
    state = world.run(
        state,
        Input::Sticks(Sticks {
            left: (-1000, 0),
            right: (0, 0),
        }),
    );
    let first = state.keyboard().picked_word();
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_secs(2),
        },
    );
    assert_eq!(
        state.keyboard().picked_word(),
        first,
        "the reloaded delay holds repeats back"
    );
}

#[test]
fn word_picking_options_must_be_in_range() {
    let good = "app_id = 'editor'\n[buttons]\n[keyboard]\nword_repeat_from = 501\nword_min_rate = 1\nword_max_rate = 100\n";
    assert!(tehuti_protocol::parse_context(good).is_ok());
    for bad in [
        "word_min_rate = 0",
        "word_max_rate = 0",
        "word_repeat_from = 1001",
        "word_repeat_from = 499",
    ] {
        let toml = format!("app_id = 'editor'\n[buttons]\n[keyboard]\n{bad}\n");
        assert!(
            tehuti_protocol::parse_context(&toml).is_err(),
            "{bad} must be rejected"
        );
    }
}

#[test]
fn speech_with_an_open_keyboard_syncs_the_context_terminal_option() {
    let mut world = World::default();
    let mut state = with_open_keyboard(&mut world, configured(Vec::new(), "editor"));
    let context =
        tehuti_protocol::parse_context("app_id = 'editor'\n[buttons]\n[keyboard]\nterminal = true").unwrap();
    state.core_mut().replace_contexts(vec![context]);
    assert!(!state.keyboard().terminal());
    let state = world.run(state, speech_event("hello, world."));
    assert!(state.keyboard().terminal());
    assert_eq!(state.keyboard().draft(), "hello, world.");
}

#[test]
fn settings_phrase_is_ignored_with_an_open_password_keyboard() {
    let mut world = World::default();
    let state = world.run(
        State::default(),
        Input::TextField {
            active: true,
            changed: true,
            kind: crate::keyboard::FieldKind::Password,
        },
    );
    let state = tap_button(&mut world, state, ButtonName::North);
    assert!(state.keyboard().is_open());
    world.trace.clear();
    let state = world.run(state, speech_event("pop the hood"));
    assert!(state.keyboard().is_open());
    assert_eq!(state.keyboard().draft(), "");
    assert!(!state.settings().open);
    assert!(world.trace.contains(&Effect::PasswordSpeechIgnored));
    assert!(!world.trace.iter().any(|effect| matches!(
        effect,
        Effect::Apply(_)
            | Effect::QueryPlugin(Event::Speech { .. })
            | Effect::DispatchPlugin {
                event: Event::Speech { .. },
                ..
            }
    )));
}

#[test]
fn settings_phrase_is_dictation_while_the_keyboard_is_open() {
    let mut world = World::default();
    let state = with_open_keyboard(&mut world, State::default());
    world.trace.clear();
    let state = world.run(state, speech_event("pop the hood"));
    assert!(state.keyboard().is_open());
    assert_eq!(state.keyboard().draft(), "pop the hood");
    assert!(!state.settings().open);
}

proptest! {
    #[test]
    fn push_to_talk_keeps_interim_on_the_powerline_and_finishes_at_the_draft_aim(
        contexts in arbitrary_contexts(),
        picked in any::<bool>(),
        phrase in prop_oneof![Just("delete".to_owned()), Just("pop the hood".to_owned()), "[a-z]{1,8}( [a-z]{1,8}){0,3}"],
    ) {
        let mut world = World { plugin_active: true, ..World::default() };
        let app = contexts[0].app_id().to_owned();
        let state = with_open_keyboard(&mut world, configured(contexts, &app));
        let mut state = world.run(state, speech_event("hello world"));
        if picked {
            state = world.run(state, Input::Sticks(Sticks { left: (-1000, 0), right: (0, 0) }));
            state = world.run(state, Input::Sticks(Sticks::default()));
            prop_assert_eq!(state.keyboard().picked_word(), Some(6..11));
        }
        state = world.run(state, Input::Speech(SpeechInput::Available));
        world.trace.clear();
        state = world.run(state, held_long_enough_to_talk(ButtonName::Record, ButtonState::Pressed));
        prop_assert!(world.trace.contains(&Effect::SpeechCommand(SpeechEffect::Start { session: 0 })), "press starts capture");
        state = world.run(state, Input::Speech(SpeechInput::Interim {
            session: 0, text: Text::new("unfinished".into()).unwrap(),
        }));
        prop_assert_eq!(&state.core().bar().segments()[1].text, "unfinished");
        prop_assert_eq!(state.keyboard().draft(), "hello world");
        state = world.run(state, held_long_enough_to_talk(ButtonName::Record, ButtonState::Released));
        prop_assert!(world.trace.contains(&Effect::SpeechCommand(SpeechEffect::Stop { session: 0, transcribe: true })), "release transcribes");
        prop_assert_eq!(state.keyboard().draft(), "hello world");
        world.trace.clear();
        let state = world.run(state, Input::Speech(SpeechInput::Transcript {
            session: 0, text: Text::new(phrase.clone()).unwrap(),
        }));
        let expected = if picked { format!("hello {phrase}") } else { format!("hello world {phrase}") };
        prop_assert_eq!(state.keyboard().draft(), expected);
        prop_assert_eq!(state.keyboard().picked_word(), None);
        prop_assert!(state.keyboard().is_open());
        prop_assert!(!state.settings().open);
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect,
            Effect::Apply(_) | Effect::QueryPlugin(Event::Speech { .. }) | Effect::DispatchPlugin { event: Event::Speech { .. }, .. }
        )), "finished speech never routes as a command");
        let outcomes: Vec<_> = settled(&world.trace).into_iter().map(|(_, outcome)| outcome).collect();
        prop_assert_eq!(outcomes, vec![preview::SpeechOutcome::Typed], "finished speech settles once, as typed");
    }
}

proptest! {
    #[test]
    fn opening_an_overlay_releases_application_keys(
        mapping in prop::sample::select(vec![("south", ButtonName::South), ("west", ButtonName::West), ("dpad_up", ButtonName::DpadUp)]),
        key in prop::sample::select(vec![KeyName::X, KeyName::Z]),
        overlay in 0_u8..5,
    ) {
        let (button, name) = mapping;
        let key_name = if key == KeyName::X { "x" } else { "z" };
        let context = tehuti_protocol::parse_context(&format!(
            "app_id = 'editor'\n[buttons]\n{button} = {{ key = '{key_name}', hold = true }}",
        )).unwrap();
        let mut world = World::default();
        let state = configured(vec![context], "editor");
        let state = world.run(state, pad_button(name, ButtonState::Pressed));
        prop_assert_eq!(held_key_effects(&world), vec![Action::KeyDown { key }]);
        world.trace.clear();
        let state = match overlay {
            0 => hold_guide(&mut world, state),
            1 => world.run(state, speech_event("pop the hood")),
            2 => world.run(state, speech_event("keyboard")),
            3 => {
                let state = tap_button(&mut world, state, ButtonName::Select);
                tap_button(&mut world, state, ButtonName::Select)
            }
            _ => world.run(state, Input::SecretPrompt(true)),
        };
        prop_assert_eq!(held_key_effects(&world), vec![Action::KeyUp { key }]);
        world.trace.clear();
        let _state = world.run(state, pad_button(name, ButtonState::Released));
        prop_assert!(held_key_effects(&world).is_empty(), "the later physical release is already balanced");
    }

    #[test]
    fn opening_an_overlay_releases_the_pointer(
        contexts in arbitrary_contexts(),
        right in any::<bool>(),
        overlay in 0_u8..4,
    ) {
        let mut world = World::default();
        let state = world.run(configured_mouse(contexts), pad_button(ButtonName::Select, ButtonState::Pressed));
        let state = finish_view_double_tap(&mut world, state);
        let state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
        let name = if right { ButtonName::East } else { ButtonName::South };
        let button = if right { PointerButton::Right } else { PointerButton::Left };
        let state = world.run(state, pad_button(name, ButtonState::Pressed));
        world.trace.clear();
        let _state = match overlay {
            0 => hold_guide(&mut world, state),
            1 => world.run(state, speech_event("pop the hood")),
            2 => world.run(state, speech_event("keyboard")),
            _ => world.run(state, Input::SecretPrompt(true)),
        };
        prop_assert!(world.trace.contains(&Effect::Click { button, pressed: false }), "opening releases the drag");
        prop_assert!(!world.trace.contains(&Effect::MouseMode(false)), "opening an overlay preserves mouse mode");
    }
}

#[test]
fn nintendo_settings_confirm_on_east_and_go_back_on_south() {
    let mut world = World::default();
    let mut state = State::default();
    state.core_mut().set_pad_family(crate::pad::PadFamily::Nintendo);
    let state = world.run(state, speech_event("pop the hood"));
    assert_eq!(
        settings_hints(&state),
        ["D-pad", "Move", "A", "Open", "B", "Close"]
    );
    let state = tap_button(&mut world, state, ButtonName::East);
    assert_eq!(state.settings().page, Page::Display);
    let state = tap_button(&mut world, state, ButtonName::South);
    assert_eq!(state.settings().page, Page::Categories);
    let state = tap_button(&mut world, state, ButtonName::South);
    assert!(!state.settings().open);
}

#[test]
fn settings_hints_and_navigation_follow_the_connected_pad_family() {
    let mut world = World::default();
    let mut state = State::default();
    state.core_mut().set_pad_family(crate::pad::PadFamily::Symbols);
    let state = world.run(state, speech_event("pop the hood"));
    assert_eq!(
        settings_hints(&state),
        ["D-pad", "Move", "Cross", "Open", "Circle", "Close"]
    );
    let state = tap_button(&mut world, state, ButtonName::South);
    assert_eq!(state.settings().page, Page::Display);
    assert_eq!(
        settings_hints(&state),
        ["D-pad", "Move", "Cross", "Apply", "Circle", "Back"]
    );
    let state = tap_button(&mut world, state, ButtonName::East);
    assert_eq!(state.settings().page, Page::Categories);
    let state = tap_button(&mut world, state, ButtonName::East);
    assert!(!state.settings().open);
}

#[test]
fn interactive_views_keep_the_pad_while_a_secret_prompt_is_visible() {
    for overlay in 0..3 {
        let mut world = World {
            secret_consumes: true,
            ..World::default()
        };
        let state = match overlay {
            0 => with_open_keyboard(&mut world, State::default()),
            1 => world.run(State::default(), speech_event("pop the hood")),
            _ => {
                let state = tap_button(&mut world, State::default(), ButtonName::Select);
                tap_button(&mut world, state, ButtonName::Select)
            }
        };
        let state = world.run(state, Input::SecretPrompt(true));
        world.trace.clear();
        let state = tap_button(&mut world, state, ButtonName::South);
        assert!(
            !world
                .trace
                .iter()
                .any(|effect| matches!(effect, Effect::ConfirmSecret(_))),
            "the active view keeps confirm input"
        );
        match overlay {
            0 => assert_ne!(state.keyboard().draft(), ""),
            1 => assert_eq!(state.settings().page, Page::Display),
            _ => assert!(world.trace.contains(&Effect::Click {
                button: PointerButton::Left,
                pressed: true
            })),
        }
    }
}

#[test]
fn settings_back_cancels_a_mode_change_while_the_backend_applies_it() {
    let mut world = World::default();
    let state = open_display_expanded(&mut world);
    world.trace.clear();
    let state = settings_button(&mut world, state, ButtonName::South);
    assert!(world.trace.contains(&Effect::SettingsMode(1)));
    let state = settings_button(&mut world, state, ButtonName::West);
    assert!(
        state.settings().open,
        "an unrelated button keeps the pending view open"
    );
    let state = settings_button(&mut world, state, ButtonName::East);
    assert!(!state.settings().open, "Back closes the pending view");
    world.trace.clear();
    let _state = world.run(state, Input::ModeApplied(Some(1)));
    assert!(
        world.trace.contains(&Effect::SettingsMode(0)),
        "the completed change reverts after Back"
    );
}

proptest! {
    #[test]
    fn configured_push_to_talk_keeps_priority_over_secret_confirmation(
        mut contexts in arbitrary_contexts(),
        symbols in any::<bool>(),
    ) {
        contexts.insert(0, tehuti_protocol::parse_context(
            "app_id = '*'\npush_to_talk = ['south']\n[buttons]",
        ).unwrap());
        let mut world = World { secret_consumes: true, ..World::default() };
        let mut state = configured(contexts, "voice-test");
        if symbols {
            state.core_mut().set_pad_family(crate::pad::PadFamily::Symbols);
        }
        let state = world.run(state, Input::Speech(SpeechInput::Available));
        let state = world.run(state, Input::SecretPrompt(true));
        world.trace.clear();
        let state = world.run(state, held_long_enough_to_talk(ButtonName::South, ButtonState::Pressed));
        let _state = world.run(state, held_long_enough_to_talk(ButtonName::South, ButtonState::Released));
        prop_assert!(!world.trace.iter().any(|effect| matches!(effect, Effect::ConfirmSecret(_))), "configured push-to-talk owns its button");
        prop_assert!(world.trace.contains(&Effect::SpeechCommand(SpeechEffect::Start { session: 0 })), "the press starts capture");
        prop_assert!(world.trace.contains(&Effect::SpeechCommand(SpeechEffect::Stop { session: 0, transcribe: true })), "the release transcribes capture");
    }
}

proptest! {
    #[test]
    fn a_plugin_exit_applies_its_pending_fallback_once(
        mut contexts in arbitrary_contexts(),
        text in "[a-z]{1,12}",
        plugin in 0_usize..8,
    ) {
        contexts.insert(0, tehuti_protocol::parse_context(&format!(
            "app_id = 'editor'\n[buttons]\n[speech]\ndispatch = {{ text = {} }}",
            toml::Value::String(text.clone()),
        )).unwrap());
        let mut world = World {
            plugin_active: true,
            request: Some((RequestKey { plugin, request_id: 1 }, vec![Permission::Text])),
            ..World::default()
        };
        let state = world.run(configured(contexts, "editor"), speech_event("dispatch"));
        prop_assert_eq!(state.core().pending_decisions(), 1);
        world.trace.clear();
        let state = world.run(state, Input::PluginExited { plugin });
        prop_assert_eq!(state.core().pending_decisions(), 0);
        prop_assert_eq!(&without_routing(&world.trace), &vec![Effect::PluginAction(Action::Text { text: Text::new(text).unwrap() })]);
        let ran = settled(&world.trace);
        prop_assert!(ran.len() == 1 && matches!(ran[0].1, preview::SpeechOutcome::Ran(_)), "the fallback settles the take once as a command that ran: {:?}", ran);
        world.trace.clear();
        let _state = world.run(state, Input::PluginExited { plugin });
        prop_assert!(world.trace.is_empty());
    }
}

#[test]
fn spoken_wallpaper_unlock_is_consumed_before_context_dictation() {
    let mut world = World::default();
    let state = settings_event(
        &mut world,
        State::default(),
        Event::Speech {
            text: Text::new(" Birds of a feather. ".into()).unwrap(),
        },
    );
    assert!(!state.settings().open);
    assert!(world.trace.contains(&Effect::UnlockWallpapers));
    assert!(!world.trace.iter().any(|effect| matches!(
        effect,
        Effect::DispatchPlugin { route: true, .. } | Effect::Apply(Action::Text { .. })
    )));
}

#[test]
fn wallpaper_is_not_marked_saved_before_persistence_succeeds() {
    let mut world = World::default();
    let state = world.run(
        State::default(),
        Input::Wallpapers {
            names: vec!["apteribis".into(), "bostrychia".into()],
            locked: vec![false, false],
            current: 0,
        },
    );
    let state = settings_event(
        &mut world,
        state,
        Event::Speech {
            text: Text::new("pop the hood".into()).unwrap(),
        },
    );
    let state = settings_button(&mut world, state, ButtonName::DpadDown);
    let state = settings_button(&mut world, state, ButtonName::DpadDown);
    let state = settings_button(&mut world, state, ButtonName::South);
    let state = settings_button(&mut world, state, ButtonName::DpadDown);
    world.wallpaper_save_fails = true;
    let state = settings_button(&mut world, state, ButtonName::South);
    assert!(world.trace.contains(&Effect::WallpaperSave(1)));
    assert_eq!(state.settings().wallpaper_current, 0);
}

#[test]
fn wallpaper_hints_and_save_follow_the_connected_pad_family() {
    let mut world = World::default();
    let mut state = State::default();
    state.core_mut().set_pad_family(crate::pad::PadFamily::Symbols);
    let state = world.run(
        state,
        Input::Wallpapers {
            names: vec!["first".into(), "second".into()],
            locked: vec![false, false],
            current: 0,
        },
    );
    let state = world.run(state, speech_event("pop the hood"));
    let state = tap_button(&mut world, state, ButtonName::DpadDown);
    let state = tap_button(&mut world, state, ButtonName::DpadDown);
    let state = tap_button(&mut world, state, ButtonName::South);
    assert_eq!(state.settings().page, Page::Wallpaper);
    assert_eq!(
        settings_hints(&state),
        ["D-pad", "Preview", "Cross", "Save", "Circle", "Cancel"]
    );
    let state = tap_button(&mut world, state, ButtonName::DpadDown);
    let state = tap_button(&mut world, state, ButtonName::South);
    assert_eq!(state.settings().wallpaper_current, 1);
    let state = tap_button(&mut world, state, ButtonName::East);
    assert_eq!(state.settings().page, Page::Categories);
}

#[test]
fn closing_wallpaper_settings_restores_preview_before_the_next_overlay() {
    for guide in [false, true] {
        let mut world = World::default();
        let state = world.run(
            State::default(),
            Input::Wallpapers {
                names: vec!["first".into(), "second".into()],
                locked: vec![false, false],
                current: 0,
            },
        );
        let state = world.run(state, speech_event("pop the hood"));
        let state = tap_button(&mut world, state, ButtonName::DpadDown);
        let state = tap_button(&mut world, state, ButtonName::DpadDown);
        let state = tap_button(&mut world, state, ButtonName::South);
        let state = tap_button(&mut world, state, ButtonName::DpadDown);
        world.trace.clear();
        let state = if guide {
            hold_guide(&mut world, state)
        } else {
            world.run(state, speech_event("pop the hood"))
        };
        assert!(!state.settings().open);
        assert_eq!(state.settings().wallpaper_selected, 0);
        assert!(world.trace.contains(&Effect::WallpaperPreview(0)));
        if guide {
            assert!(state.core().menu().is_some());
        }
    }
}

#[test]
fn choice_list_owns_pad_without_closing_the_keyboard_and_returns_the_original_index() {
    use crate::choice_list::{Candidate, Choice, Outcome, Slots};
    for family in [
        crate::pad::PadFamily::Letters,
        crate::pad::PadFamily::Symbols,
        crate::pad::PadFamily::Nintendo,
    ] {
        let mut world = World::default();
        let mut state = State::default();
        state.core_mut().set_pad_family(family);
        state = world.run(state, speech_event("keyboard"));
        assert!(state.keyboard().is_open());
        state = world.run(
            state,
            Input::ChoiceList(Slots {
                title: "Choose".into(),
                heard: "beta".into(),
                candidates: vec![
                    Candidate {
                        name: "zebra".into(),
                        meta: None,
                    },
                    Candidate {
                        name: "beta".into(),
                        meta: None,
                    },
                ],
                action: "Open".into(),
                ..Slots::default()
            }),
        );
        world.trace.clear();
        state = tap_button(&mut world, state, family.button(crate::pad::Role::Confirm));
        assert_eq!(
            state.choice_list().map(crate::choice_list::List::outcome),
            Some(Outcome::Picked(Choice::Candidate(1)))
        );
        assert!(state.keyboard().is_open());
        assert!(
            !world.trace.iter().any(|effect| matches!(
                effect,
                Effect::Apply(_) | Effect::Chord(_) | Effect::ConfirmSecret(_)
            )),
            "choice presses and releases stay above lower layers"
        );
    }
}

#[test]
fn choice_list_cancels_when_a_passthrough_context_owns_the_pad() {
    let mut world = World::default();
    let context =
        tehuti_protocol::parse_context("app_id = 'example-game'\nbuttons = {}\n[pad]\npassthrough = true")
            .unwrap();
    let state = configured(vec![context], "example-game");
    let state = world.run(state, Input::ChoiceList(crate::choice_list::Slots::default()));
    assert_eq!(
        state.choice_list().map(crate::choice_list::List::outcome),
        Some(crate::choice_list::Outcome::Cancelled)
    );
}

#[test]
fn choice_list_navigation_resumes_after_releasing_a_button_under_the_system_menu() {
    use crate::choice_list::{Candidate, Choice, Slots};
    let mut world = World::default();
    let slots = Slots {
        candidates: ["Alpha", "Beta", "Gamma"]
            .into_iter()
            .map(|name| Candidate {
                name: name.into(),
                meta: None,
            })
            .collect(),
        ..Slots::default()
    };
    let state = world.run(State::default(), Input::ChoiceList(slots));
    let state = world.run(state, pad_button(ButtonName::DpadDown, ButtonState::Pressed));
    let state = hold_guide(&mut world, state);
    let state = world.run(state, pad_button(ButtonName::DpadDown, ButtonState::Released));
    let state = tap_button(&mut world, state, ButtonName::East);
    let state = tap_button(&mut world, state, ButtonName::DpadDown);
    assert_eq!(
        state.choice_list().and_then(crate::choice_list::List::selected),
        Some(Choice::Candidate(2))
    );
}

#[test]
fn dpad_on_empty_desktop_does_not_launch_favourites() {
    let context = tehuti_protocol::parse_context(
        "app_id = '*'\nfavourites = ['browser.desktop']\n[buttons]\n[speech]\nBrowse = { launch = 'browser.desktop' }",
    )
    .unwrap();
    let mut world = World::default();
    let mut state = State::new(crate::State::with_contexts(vec![context]));
    for direction in [
        ButtonName::DpadLeft,
        ButtonName::DpadRight,
        ButtonName::DpadUp,
        ButtonName::DpadDown,
    ] {
        state = tap_button(&mut world, state, direction);
    }
    world.trace.clear();
    let _state = tap_button(&mut world, state, ButtonName::South);
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::Apply(Action::Launch { .. }))),
        "desktop input must not launch a configured favourite"
    );
}

#[test]
fn fuzzy_route_reports_the_phrase_and_score_for_logging() {
    let context = tehuti_protocol::parse_context(
        "app_id = '*'\n[buttons]\n[speech]\n'Start Bærekraft.' = { launch = 'garden.desktop' }\n[speech_matching]\nfuzzy = true",
    ).unwrap();
    let mut world = World::default();
    let text = Text::new("Start berekraft.".into()).unwrap();
    let _state = world.event(
        configured(vec![context], "editor"),
        Event::Speech { text: text.clone() },
    );
    let action = Action::Launch {
        desktop_entry: Text::new("garden.desktop".into()).unwrap(),
    };
    assert!(world.trace.iter().any(|effect| matches!(
        effect,
        Effect::SpeechRouted { said: Said::Words { text: routed, matched: Some(verb), first: Some(first), fuzzy: Some(fuzzy) }, .. }
            if *routed == text
                && verb == "start bærekraft"
                && *first == action
                && *fuzzy == tehuti_protocol::FuzzyMatch {
                    phrase: "Start Bærekraft.".into(),
                    action: action.clone(),
                    score: 1000
                }
    )));
    assert!(world.trace.contains(&Effect::Apply(action)));
}

#[test]
fn reserved_unit_verbs_request_a_scoped_launcher_before_contexts_or_plugins() {
    let context = tehuti_protocol::parse_context(
        "app_id = 'editor'\n[buttons]\n[speech]\n'Open blue bird' = { notify = 'shadow' }",
    )
    .unwrap();
    let state = State::new(crate::State::with_contexts(vec![context]));
    let mut world = World {
        plugin_active: true,
        ..World::default()
    };
    let state = world.event(state, focus("editor"));
    world.trace.clear();
    let _state = world.event(
        state,
        Event::Speech {
            text: Text::new("Open blue bird".into()).unwrap(),
        },
    );
    assert!(
        world
            .trace
            .contains(&Effect::OpenLauncher(crate::unit_verbs::LauncherRequest {
                kind: crate::unit_verbs::DestinationKind::Application,
                query: "blue bird".into(),
            })),
        "{:?}",
        world.trace
    );
    assert!(!world.trace.iter().any(|effect| matches!(
        effect,
        Effect::DispatchPlugin {
            event: Event::Speech { .. },
            ..
        } | Effect::Apply(_)
    )));
}

#[test]
fn unit_verbs_accept_arbitrary_query_words_and_require_a_whole_prefix() {
    use crate::unit_verbs::{DestinationKind, LauncherRequest, launcher_request};
    for (phrase, kind, query) in [
        ("OPEN blue bird!", DestinationKind::Application, "blue bird"),
        ("  ÅPNE  blå bok. ", DestinationKind::Application, "blå bok"),
        (
            "Work ON unknown project",
            DestinationKind::Project,
            "unknown project",
        ),
    ] {
        assert_eq!(
            launcher_request(phrase),
            Some(LauncherRequest {
                kind,
                query: query.into()
            })
        );
    }
    for phrase in [
        "open",
        "åpne!",
        "work on",
        "opening notes",
        "reopen notes",
        "please open notes",
    ] {
        assert_eq!(launcher_request(phrase), None, "{phrase}");
    }
}

#[test]
fn reserved_unit_verbs_remain_dictation_in_the_keyboard_and_are_ignored_in_password_fields() {
    let mut world = World::default();
    let state = world.event(
        State::default(),
        Event::Speech {
            text: Text::new("keyboard".into()).unwrap(),
        },
    );
    world.trace.clear();
    let state = world.event(
        state,
        Event::Speech {
            text: Text::new("Open notes".into()).unwrap(),
        },
    );
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::OpenLauncher(_)))
    );
    assert_eq!(state.keyboard().draft(), "Open notes");
    let state = world.run(
        state,
        Input::TextField {
            active: true,
            changed: true,
            kind: crate::keyboard::FieldKind::Password,
        },
    );
    world.trace.clear();
    let _state = world.event(
        state,
        Event::Speech {
            text: Text::new("Work on notes".into()).unwrap(),
        },
    );
    assert!(world.trace.contains(&Effect::PasswordSpeechIgnored));
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::OpenLauncher(_)))
    );
}

proptest! {
    #[test]
    fn reserved_unit_verbs_cannot_be_shadowed_by_any_context_or_plugin(
        mut contexts in arbitrary_contexts(),
        mapping in arbitrary_mapping(),
        global_mapping in arbitrary_mapping(),
        plugin_active in any::<bool>(),
        (phrase, kind) in prop::sample::select(vec![
            ("Open blue bird", crate::unit_verbs::DestinationKind::Application),
            ("Åpne blue bird", crate::unit_verbs::DestinationKind::Application),
            ("Work on blue bird", crate::unit_verbs::DestinationKind::Project),
        ]),
    ) {
        let focused = tehuti_protocol::parse_context(&format!(
            "app_id = 'editor'\n[buttons]\n[speech]\n'{phrase}' = {mapping}"
        )).unwrap();
        let global = tehuti_protocol::parse_context(&format!(
            "app_id = '*'\n[buttons]\n[speech]\n'{phrase}' = {global_mapping}"
        )).unwrap();
        contexts.insert(0, focused);
        contexts.insert(0, global);
        let mut world = World { plugin_active, ..World::default() };
        let _state = world.event(configured(contexts, "editor"), Event::Speech {
            text: Text::new(phrase.into()).unwrap(),
        });
        prop_assert!(world.trace.contains(&Effect::OpenLauncher(
            crate::unit_verbs::LauncherRequest { kind, query: "blue bird".into() }
        )), "reserved speech requests the launcher");
        prop_assert!(!world.trace.iter().any(|effect| matches!(
            effect,
            Effect::Apply(_) | Effect::DispatchPlugin { event: Event::Speech { .. }, .. }
        )), "reserved speech cannot reach mappings or plugins");
    }
}

#[test]
fn the_invitation_leaves_other_buttons_to_the_desktop() {
    let mut world = World::default();
    let state = world.run(
        State::default(),
        Input::Launcher(Box::new(crate::launcher::Launcher::invitation(Some("Share")))),
    );
    let state = world.event(
        state,
        Event::Button {
            name: ButtonName::Select,
            state: ButtonState::Pressed,
        },
    );
    assert!(state.launcher().is_some(), "Select does not close the invitation");
    let state = world.event(
        state,
        Event::Button {
            name: ButtonName::East,
            state: ButtonState::Pressed,
        },
    );
    assert!(state.launcher().is_none(), "Back still cancels it");
}

#[test]
fn launcher_controller_confirmation_becomes_a_route_effect() {
    let mut world = World::default();
    let launcher = crate::launcher::Launcher::new(
        "browser",
        vec![crate::launcher::Destination {
            name: "Browser".into(),
            extra_names: Vec::new(),
            keywords: Vec::new(),
            route: "Browser (app)".into(),
            open: false,
            focused: false,
            safety: crate::launcher::Safety::Launch,
            settings: false,
        }],
        None,
    );
    let state = world.run(State::default(), Input::Launcher(Box::new(launcher)));
    world.trace.clear();
    let _state = world.event(
        state,
        Event::Button {
            name: ButtonName::South,
            state: ButtonState::Pressed,
        },
    );
    assert!(
        world.trace.contains(&Effect::ChooseLauncher(0)),
        "{:?}",
        world.trace
    );
}

#[test]
fn launcher_allows_push_to_talk_and_replaces_its_query() {
    let mut world = World::default();
    let launcher = crate::launcher::Launcher::new(
        "browser",
        vec![crate::launcher::Destination {
            name: "Browser".into(),
            extra_names: Vec::new(),
            keywords: Vec::new(),
            route: "Browser (app)".into(),
            open: false,
            focused: false,
            safety: crate::launcher::Safety::Launch,
            settings: false,
        }],
        None,
    );
    let state = world.run(State::default(), Input::Speech(SpeechInput::Available));
    let state = world.run(state, Input::Launcher(Box::new(launcher)));
    world.trace.clear();
    let state = world.event(
        state,
        Event::Button {
            name: ButtonName::Record,
            state: ButtonState::Pressed,
        },
    );
    assert!(
        world.trace.iter().any(|effect| matches!(
            effect,
            Effect::SpeechCommand(crate::speech::SpeechEffect::Start { .. })
        )),
        "{:?}",
        world.trace
    );
    world.trace.clear();
    let _state = world.event(
        state,
        Event::Speech {
            text: Text::new("library".into()).unwrap(),
        },
    );
    assert!(
        world
            .trace
            .contains(&Effect::OpenLauncher(crate::unit_verbs::LauncherRequest {
                kind: crate::unit_verbs::DestinationKind::Application,
                query: "library".into()
            }))
    );
}

#[test]
fn start_release_reaches_the_plugin_after_guide_is_pressed() {
    let mut world = World {
        plugin_active: true,
        ..World::default()
    };
    let mut state = world.event(State::default(), focus("org.example.Game"));
    state = world.run(state, pad_button(ButtonName::Start, ButtonState::Pressed));
    state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
    world.trace.clear();
    let _state = world.run(state, pad_button(ButtonName::Start, ButtonState::Released));
    assert!(world.trace.iter().any(|effect| matches!(
        effect,
        Effect::DispatchPlugin {
            event: Event::Button {
                name: ButtonName::Start,
                state: ButtonState::Released
            },
            route: true
        }
    )));
}

#[test]
fn volume_speech_opens_a_gauge_and_stick_release_commits() {
    let mut world = World::default();
    let state = world.run(State::default(), speech_event("volume"));
    assert!(world.trace.contains(&Effect::ReadVolume));
    let state = world.run(state, Input::Volume(Some(50)));
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), Some(50));
    let state = world.run(
        state,
        Input::Sticks(Sticks {
            left: (0, -1000),
            right: (0, 0),
        }),
    );
    let state = world.event(
        state,
        Event::Tick {
            elapsed: Duration::from_millis(100),
        },
    );
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), Some(55));
    assert!(world.trace.contains(&Effect::SetVolume(55)));
    let state = world.run(state, Input::Sticks(Sticks::default()));
    assert!(
        state.adjuster().is_some(),
        "gauge must stay up after the stick centres"
    );
    let state = world.event(
        state,
        Event::Tick {
            elapsed: crate::adjuster::HIDE_DELAY,
        },
    );
    assert!(state.adjuster().is_none());
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::Scroll { .. } | Effect::MovePointer { .. }))
    );
}

#[test]
fn east_reverts_volume_and_south_commits_without_enter() {
    for (button, expected) in [(ButtonName::East, 50), (ButtonName::South, 55)] {
        let mut world = World::default();
        let state = world.run(State::default(), speech_event("volume"));
        let state = world.run(state, Input::Volume(Some(50)));
        let state = world.run(
            state,
            Input::Sticks(Sticks {
                left: (0, -1000),
                right: (0, 0),
            }),
        );
        let state = world.event(
            state,
            Event::Tick {
                elapsed: Duration::from_millis(100),
            },
        );
        let state = tap_button(&mut world, state, button);
        assert!(state.adjuster().is_none());
        assert_eq!(
            world
                .trace
                .iter()
                .filter_map(|effect| if let Effect::SetVolume(value) = effect {
                    Some(*value)
                } else {
                    None
                })
                .next_back(),
            Some(expected)
        );
        assert!(
            !world
                .trace
                .iter()
                .any(|effect| matches!(effect, Effect::Apply(Action::Key { .. })))
        );
    }
}

#[test]
fn plugin_named_adjusters_run_in_core_and_report_preview_and_commit() {
    let mut world = World::default();
    let spec: tehuti_protocol::Adjuster =
        toml::from_str("name = 'contrast'\nminimum = 0\nmaximum = 200\nvalue = 80\n").unwrap();
    let state = world.run(State::default(), Input::Adjusters(vec![(3, spec)]));
    let state = world.run(state, speech_event("Contrast."));
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), Some(80));
    world.trace.clear();
    let state = world.run(
        state,
        Input::Sticks(Sticks {
            left: (0, -1000),
            right: (0, 0),
        }),
    );
    let state = world.event(
        state,
        Event::Tick {
            elapsed: Duration::from_millis(100),
        },
    );
    assert!(world.trace.contains(&Effect::AdjusterValue {
        plugin: 3,
        name: "contrast".into(),
        value: 90,
        finished: false
    }));
    let state = world.run(state, Input::Sticks(Sticks::default()));
    let state = world.event(
        state,
        Event::Tick {
            elapsed: crate::adjuster::HIDE_DELAY,
        },
    );
    assert!(state.adjuster().is_none());
    assert!(world.trace.contains(&Effect::AdjusterValue {
        plugin: 3,
        name: "contrast".into(),
        value: 90,
        finished: true
    }));
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::DispatchPlugin { .. } | Effect::Scroll { .. }))
    );
}

#[test]
fn cancelling_before_volume_arrives_never_opens_a_gauge_or_sends_enter() {
    let mut world = World::default();
    let state = world.run(State::default(), speech_event("volume"));
    let state = tap_button(&mut world, state, ButtonName::East);
    let state = world.run(state, Input::Volume(Some(50)));
    assert!(state.adjuster().is_none());
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::Apply(Action::Key { .. })))
    );
}

#[test]
fn changing_focus_reverts_preview_and_ignores_a_late_volume_read() {
    let mut world = World::default();
    let state = world.run(State::default(), speech_event("volume"));
    let state = world.run(state, Input::Volume(Some(50)));
    let state = world.run(
        state,
        Input::Sticks(Sticks {
            left: (0, -1000),
            right: (0, 0),
        }),
    );
    let state = world.event(
        state,
        Event::Tick {
            elapsed: Duration::from_millis(100),
        },
    );
    world.trace.clear();
    let state = world.event(state, focus("org.example.Editor"));
    assert!(state.adjuster().is_none());
    assert!(world.trace.contains(&Effect::SetVolume(50)));
    let state = world.run(state, speech_event("volume"));
    let state = world.event(state, focus("org.example.Terminal"));
    let state = world.run(state, Input::Volume(Some(80)));
    assert!(state.adjuster().is_none());
}

proptest! {
    #[test]
    fn volume_stays_in_range_and_east_restores_the_start(contexts in arbitrary_contexts(), value in 0_u8..=100, vertical in -1000_i16..=1000, ticks in 1..40_usize) {
        let mut world = World::default();
        let state = world.run(configured(contexts, "org.example.Editor"), speech_event("volume"));
        let mut state = world.run(state, Input::Volume(Some(value)));
        state = world.run(state, Input::Sticks(Sticks { left: (0, vertical), right: (0, 0) }));
        for _ in 0..ticks { state = world.event(state, Event::Tick { elapsed: Duration::from_millis(100) }); }
        prop_assert!(state.adjuster().is_some_and(|gauge| (0..=100).contains(&gauge.value())));
        world.trace.clear();
        let state = tap_button(&mut world, state, ButtonName::East);
        prop_assert!(state.adjuster().is_none());
        prop_assert!(world.trace.contains(&Effect::SetVolume(value)));
    }
}

fn last_window_size(world: &World) -> Option<(crate::adjuster::SizeAxis, u32)> {
    world.trace.iter().rev().find_map(|effect| {
        if let Effect::SetWindowSize { axis, millionths } = effect {
            Some((*axis, *millionths))
        } else {
            None
        }
    })
}

#[test]
fn width_then_two_steps_right_then_south_sets_two_thirds() {
    use crate::adjuster::SizeAxis;
    for (phrase, axis) in [("width", SizeAxis::Width), ("height", SizeAxis::Height)] {
        let mut world = World::default();
        let state = world.run(State::default(), speech_event(phrase));
        assert!(world.trace.contains(&Effect::ReadWindowSize(axis)));
        let state = world.run(state, Input::WindowSize(Some(333_333)));
        assert!(state.adjuster().is_some_and(crate::adjuster::Gauge::is_stepper));
        let state = tap_button(&mut world, state, ButtonName::DpadRight);
        assert_eq!(last_window_size(&world), Some((axis, 500_000)), "{phrase}");
        let state = tap_button(&mut world, state, ButtonName::DpadRight);
        assert_eq!(last_window_size(&world), Some((axis, 666_667)), "{phrase}");
        let state = tap_button(&mut world, state, ButtonName::South);
        assert!(state.adjuster().is_none());
        assert_eq!(last_window_size(&world), Some((axis, 666_667)), "{phrase}");
    }
}

#[test]
fn east_restores_the_exact_original_window_size() {
    let mut world = World::default();
    let state = world.run(State::default(), speech_event("width"));
    let state = world.run(state, Input::WindowSize(Some(400_000)));
    let state = tap_button(&mut world, state, ButtonName::DpadRight);
    let state = tap_button(&mut world, state, ButtonName::DpadRight);
    let state = tap_button(&mut world, state, ButtonName::East);
    assert!(state.adjuster().is_none());
    assert_eq!(
        last_window_size(&world),
        Some((crate::adjuster::SizeAxis::Width, 400_000))
    );
}

fn stack_steps(world: &World) -> Vec<crate::adjuster::StackStep> {
    world
        .trace
        .iter()
        .filter_map(|effect| {
            if let Effect::LayoutCommand(step) = effect {
                Some(*step)
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn zoom_closes_by_itself_or_on_focus_change_without_touching_the_volume() {
    let context = tehuti_protocol::parse_context(
        "app_id = 'reader'\n[buttons]\n[speech]\n[zoom]\nin = { key = 'keypad_add', mods = ['ctrl'] }\n",
    )
    .unwrap();
    let idle = |elapsed| Input::Event {
        event: Event::Tick { elapsed },
        elapsed,
    };
    for leave_by_focus in [false, true] {
        let mut world = World::default();
        let mut state = State::default();
        state.replace_contexts(vec![context.clone()]);
        state = world.event(state, focus("reader"));
        state = world.run(state, speech_event("zoom"));
        for phase in [ButtonState::Pressed, ButtonState::Released] {
            state = world.event(
                state,
                Event::Button {
                    name: ButtonName::DpadUp,
                    state: phase,
                },
            );
        }
        if leave_by_focus {
            state = world.event(state, focus("other"));
        } else {
            let almost = crate::adjuster::HIDE_DELAY.saturating_sub(Duration::from_millis(1));
            state = world.run(state, idle(almost));
            assert!(state.adjuster().is_some(), "zoom stays open until the delay ends");
            state = world.run(state, idle(Duration::from_millis(1)));
        }
        assert!(state.adjuster().is_none(), "focus change: {leave_by_focus}");
        assert!(
            !world
                .trace
                .iter()
                .any(|effect| matches!(effect, Effect::SetVolume(_))),
            "{:?}",
            world.trace
        );
    }
}

#[test]
fn stack_dpad_steps_and_closes_on_confirm_or_back() {
    use crate::adjuster::StackStep;
    let mut world = World::default();
    let state = world.run(State::default(), speech_event("stack"));
    assert!(
        state.adjuster().is_some_and(crate::adjuster::Gauge::is_stack),
        "saying stack opens stack mode"
    );
    let state = tap_button(&mut world, state, ButtonName::DpadLeft);
    let state = tap_button(&mut world, state, ButtonName::DpadRight);
    let state = tap_button(&mut world, state, ButtonName::DpadUp);
    let state = tap_button(&mut world, state, ButtonName::DpadDown);
    assert_eq!(
        stack_steps(&world),
        vec![
            StackStep::Left,
            StackStep::Right,
            StackStep::Upward,
            StackStep::Downward,
        ],
        "D-pad drives stack commands"
    );
    let state = tap_button(&mut world, state, ButtonName::South);
    assert!(state.adjuster().is_none(), "confirm closes stack mode");
    let state = world.run(state, speech_event("stack"));
    assert!(state.adjuster().is_some_and(crate::adjuster::Gauge::is_stack));
    let state = tap_button(&mut world, state, ButtonName::East);
    assert!(state.adjuster().is_none(), "back closes stack mode");
}

#[test]
fn stack_diagonal_flicks_rearm_after_centring() {
    use crate::adjuster::StackStep;
    for (left, right, expected) in [
        ((800, -700), (0, 0), StackStep::Right),
        ((-800, 700), (0, 0), StackStep::Left),
        ((700, -800), (0, 0), StackStep::Upward),
        ((-700, 800), (0, 0), StackStep::Downward),
        ((0, 0), (800, -700), StackStep::PullFromLeft),
        ((0, 0), (-800, 700), StackStep::PullFromRight),
    ] {
        let mut world = World::default();
        let mut state = world.run(State::default(), speech_event("stack"));
        state = world.run(state, Input::Sticks(Sticks { left, right }));
        assert_eq!(stack_steps(&world), vec![expected]);
        state = world.run(state, Input::Sticks(Sticks { left, right }));
        assert_eq!(stack_steps(&world), vec![expected]);
        state = world.run(state, Input::Sticks(Sticks::default()));
        let cardinal = if left == (0, 0) {
            Sticks {
                left: (0, 0),
                right: (800, 0),
            }
        } else {
            Sticks {
                left: (800, 0),
                right: (0, 0),
            }
        };
        state = world.run(state, Input::Sticks(cardinal));
        let _state = world.run(state, Input::Sticks(cardinal));
        let next = if left == (0, 0) {
            StackStep::PullFromLeft
        } else {
            StackStep::Right
        };
        assert_eq!(stack_steps(&world), vec![expected, next]);
    }
}

#[test]
fn stack_right_vertical_flick_does_not_latch() {
    use crate::adjuster::StackStep;
    for vertical in [(0, -900), (0, 900), (700, -800), (-700, 800)] {
        let mut world = World::default();
        let mut state = world.run(State::default(), speech_event("stack"));
        state = world.run(
            state,
            Input::Sticks(Sticks {
                left: (0, 0),
                right: vertical,
            }),
        );
        assert_eq!(stack_steps(&world), Vec::<StackStep>::new());
        let horizontal = Sticks {
            left: (0, 0),
            right: (-900, 0),
        };
        state = world.run(state, Input::Sticks(horizontal));
        let _state = world.run(state, Input::Sticks(horizontal));
        assert_eq!(stack_steps(&world), vec![StackStep::PullFromRight]);
    }
}

#[test]
fn stack_left_and_right_sticks_set_column_precedence() {
    use crate::adjuster::StackStep;
    let mut world = World::default();
    let mut state = world.run(State::default(), speech_event("stack"));
    for sample in [
        Sticks {
            left: (-800, 0),
            right: (0, 0),
        },
        Sticks {
            left: (-900, 0),
            right: (0, 0),
        },
        Sticks::default(),
        Sticks {
            left: (800, 0),
            right: (0, 0),
        },
        Sticks::default(),
        Sticks {
            left: (0, 0),
            right: (-800, 0),
        },
        Sticks {
            left: (0, 0),
            right: (-900, 0),
        },
        Sticks::default(),
        Sticks {
            left: (0, 0),
            right: (800, 0),
        },
    ] {
        state = world.run(state, Input::Sticks(sample));
    }
    assert_eq!(
        stack_steps(&world),
        vec![
            StackStep::Left,
            StackStep::Right,
            StackStep::PullFromRight,
            StackStep::PullFromLeft,
        ],
        "left stick moves focused window into neighbour; right stick pulls neighbour into focused column"
    );
}

proptest! {
    #[test]
    fn the_size_stepper_stays_on_its_list_and_east_restores_the_start(
        start in 1_u32..=1_000_000,
        presses in prop::collection::vec(prop::bool::ANY, 0..12),
    ) {
        let mut world = World::default();
        let state = world.run(State::default(), speech_event("height"));
        let mut state = world.run(state, Input::WindowSize(Some(start)));
        for right in presses {
            state = tap_button(&mut world, state, if right { ButtonName::DpadRight } else { ButtonName::DpadLeft });
            let (_, now) = last_window_size(&world).unwrap_or((crate::adjuster::SizeAxis::Height, start));
            prop_assert!(now == start || crate::adjuster::SIZE_STEPS.contains(&now));
        }
        let state = tap_button(&mut world, state, ButtonName::East);
        prop_assert!(state.adjuster().is_none());
        prop_assert_eq!(last_window_size(&world).map(|(_, size)| size), Some(start));
    }
}

#[test]
fn holding_guide_over_an_adjuster_opens_the_system_menu_and_reverts() {
    let mut world = World::default();
    let state = world.run(State::default(), speech_event("volume"));
    let state = world.run(state, Input::Volume(Some(50)));
    let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
    let state = world.event(
        state,
        Event::Tick {
            elapsed: Duration::from_millis(500),
        },
    );
    assert!(state.core().menu().is_some());
    assert!(state.adjuster().is_none());
    assert!(world.trace.contains(&Effect::SetVolume(50)));
}

#[test]
fn volume_takes_the_pad_from_a_passthrough_application_until_commit() {
    let context = tehuti_protocol::parse_context(
        "app_id = 'org.example.Game'\nbuttons = {}\n[pad]\npassthrough = true",
    )
    .unwrap();
    let mut world = World::default();
    let state = world.run(
        configured(vec![context], "org.example.Game"),
        speech_event("volume"),
    );
    assert!(world.trace.contains(&Effect::ReadVolume));
    let state = world.run(state, Input::Volume(Some(50)));
    assert!(state.overlay_owns_pad());
    let state = world.run(
        state,
        Input::Sticks(Sticks {
            left: (0, -1000),
            right: (0, 0),
        }),
    );
    let state = world.event(
        state,
        Event::Tick {
            elapsed: Duration::from_millis(100),
        },
    );
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), Some(55));
    let state = world.run(state, Input::Sticks(Sticks::default()));
    let state = world.event(
        state,
        Event::Tick {
            elapsed: crate::adjuster::HIDE_DELAY,
        },
    );
    assert!(!state.overlay_owns_pad());
}

#[test]
fn a_stick_held_while_the_volume_read_is_pending_moves_the_gauge_once_it_opens() {
    let mut world = World::default();
    let state = world.run(State::default(), speech_event("volume"));
    let state = world.run(
        state,
        Input::Sticks(Sticks {
            left: (0, -1000),
            right: (0, 0),
        }),
    );
    let state = world.run(state, Input::Volume(Some(50)));
    let state = world.event(
        state,
        Event::Tick {
            elapsed: Duration::from_millis(100),
        },
    );
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), Some(55));
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::Scroll { .. } | Effect::MovePointer { .. })),
        "the held stick belongs to the gauge, not the pointer"
    );
}

#[test]
fn volume_speech_opens_the_gauge_over_the_empty_desktop_invitation() {
    let mut world = World::default();
    let state = world.run(
        State::default(),
        Input::Launcher(Box::new(crate::launcher::Launcher::invitation(None))),
    );
    let state = world.run(state, speech_event("volume"));
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::OpenLauncher(_))),
        "volume is not a launcher search"
    );
    assert!(world.trace.contains(&Effect::ReadVolume));
    let state = world.run(state, Input::Volume(Some(50)));
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), Some(50));
}

#[test]
fn tool_words_run_before_plugin_routing_in_every_context() {
    for passthrough in [false, true] {
        for (word, active) in [("keyboard", false), ("mouse mode", true)] {
            let context = tehuti_protocol::parse_context(&format!(
                "app_id = 'org.example.Game'\nbuttons = {{}}\n[pad]\npassthrough = {passthrough}"
            ))
            .unwrap();
            let mut world = World {
                plugin_active: true,
                ..World::default()
            };
            let mut state = configured(vec![context], "org.example.Game");
            state = world.run(state, speech_event(word));
            assert_eq!(
                state.keyboard().is_open(),
                !active,
                "{word}, passthrough = {passthrough}"
            );
            assert_eq!(state.overlay_owns_pad(), passthrough);
            assert!(
                !world.trace.iter().any(|effect| matches!(
                    effect,
                    Effect::QueryPlugin(Event::Speech { .. })
                        | Effect::DispatchPlugin {
                            event: Event::Speech { .. },
                            ..
                        }
                )),
                "plugins never see {word}"
            );
            let outcomes = settled(&world.trace);
            assert!(
                outcomes.len() == 1 && matches!(outcomes[0].1, preview::SpeechOutcome::Ran(_)),
                "{word} settles once, as a command that ran: {outcomes:?}"
            );
            if active {
                assert!(world.trace.contains(&Effect::MouseMode(true)));
                state = world.run(state, speech_event("Mouse mode."));
                assert!(!state.overlay_owns_pad(), "saying it again releases the pad");
                assert!(world.trace.contains(&Effect::MouseMode(false)));
            }
        }
    }
}

#[test]
fn gauge_hide_delay_restarts_on_every_change() {
    let mut world = World::default();
    let state = world.run(State::default(), speech_event("volume"));
    let mut state = world.run(state, Input::Volume(Some(50)));
    let half = crate::adjuster::HIDE_DELAY / 2;
    let tick = |elapsed| Event::Tick { elapsed };
    for _ in 0..3 {
        state = world.run(
            state,
            Input::Sticks(Sticks {
                left: (0, -1000),
                right: (0, 0),
            }),
        );
        state = world.event(state, tick(Duration::from_millis(100)));
        state = world.run(state, Input::Sticks(Sticks::default()));
        state = world.event(state, tick(half));
        assert!(
            state.adjuster().is_some(),
            "still within the delay since the last change"
        );
    }
    state = world.event(state, tick(half));
    assert!(state.adjuster().is_none());
    assert!(
        world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::SetVolume(_)))
    );
}

#[test]
fn brightness_voice_sets_absolute_levels_and_clamps_out_of_range_values() {
    use crate::adjuster::{BRIGHTNESS_MAX, BRIGHTNESS_MIN};
    let cases = [
        ("Brightness 40", 40, "brightness 40"),
        ("brightness 40%", 40, "brightness 40"),
        ("brightness 40 percent", 40, "brightness 40"),
        ("brightness forty five", 45, "brightness 45"),
        ("brightness maximum", BRIGHTNESS_MAX, "brightness maximum"),
        ("brightness minimum", BRIGHTNESS_MIN, "brightness minimum"),
        ("brightness 0", BRIGHTNESS_MIN, "brightness minimum"),
        ("brightness 150", BRIGHTNESS_MAX, "brightness maximum"),
    ];
    for (phrase, expected_level, expected_bar) in cases {
        let mut world = World::default();
        let state = world.run(State::default(), speech_event(phrase));
        assert!(
            state.adjuster().is_none(),
            "direct voice destination must not lock the pad: {phrase}"
        );
        assert!(
            world.trace.contains(&Effect::SetBrightness(expected_level)),
            "{phrase} must set brightness to {expected_level}: {:?}",
            world.trace
        );
        assert!(
            state
                .core()
                .bar()
                .segments()
                .iter()
                .any(|segment| segment.text == expected_bar),
            "{phrase} must show {expected_bar} on the bar: {:?}",
            state.core().bar().segments()
        );
    }
    for relative in ["brighter", "dimmer", "brightness up", "brightness down"] {
        let mut world = World::default();
        let state = world.run(State::default(), speech_event(relative));
        assert!(
            state.adjuster().is_none(),
            "relative step phrase must not open brightness: {relative}"
        );
        assert!(
            !world
                .trace
                .iter()
                .any(|effect| matches!(effect, Effect::ReadBrightness | Effect::SetBrightness(_))),
            "steps must never go on voice: {relative}"
        );
    }
}

#[test]
fn every_brightness_unit_label_parses_back_to_its_own_level() {
    use crate::adjuster::{
        BRIGHTNESS_MAX, BRIGHTNESS_MIN, BrightnessPhrase, brightness_unit_name, parse_brightness_phrase,
    };
    assert_eq!(brightness_unit_name(BRIGHTNESS_MIN), "brightness minimum");
    assert_eq!(brightness_unit_name(BRIGHTNESS_MAX), "brightness maximum");
    assert_eq!(brightness_unit_name(40), "brightness 40");
    for level in BRIGHTNESS_MIN..=BRIGHTNESS_MAX {
        let label = brightness_unit_name(level);
        assert_eq!(
            parse_brightness_phrase(&label),
            Some(BrightnessPhrase::Set(level)),
            "signpost {label:?} must match the level {level}"
        );
    }
}

#[test]
fn brightness_pad_nudges_by_fixed_step_and_confirms_with_south() {
    use crate::adjuster::BRIGHTNESS_STEP;
    let mut world = World::default();
    let state = world.run(State::default(), speech_event("brightness"));
    assert!(
        world.trace.contains(&Effect::ReadBrightness),
        "saying brightness must read hardware level"
    );
    let state = world.run(state, Input::Brightness(Some(40)));
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), Some(40));
    assert_eq!(
        state
            .adjuster()
            .map(crate::adjuster::Gauge::unit_label)
            .as_deref(),
        Some("brightness 40")
    );
    let state = tap_button(&mut world, state, ButtonName::DpadUp);
    let after_up = 40_u8.saturating_add(BRIGHTNESS_STEP);
    assert_eq!(
        state.adjuster().map(crate::adjuster::Gauge::value),
        Some(i32::from(after_up))
    );
    assert!(
        world.trace.contains(&Effect::SetBrightness(after_up)),
        "first nudge must step by BRIGHTNESS_STEP"
    );
    let state = tap_button(&mut world, state, ButtonName::DpadDown);
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), Some(40));
    let state = world.run(state, speech_event("brightness maximum"));
    assert_eq!(
        state
            .adjuster()
            .map(crate::adjuster::Gauge::unit_label)
            .as_deref(),
        Some("brightness maximum")
    );
    let state = tap_button(&mut world, state, ButtonName::South);
    assert!(
        state.adjuster().is_none(),
        "confirm must close the brightness adjuster"
    );
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::Apply(Action::Key { .. }))),
        "confirming brightness must not leak Enter"
    );
    assert!(
        state
            .core()
            .bar()
            .segments()
            .iter()
            .any(|segment| segment.text == "brightness maximum"),
        "confirmed brightness unit must show on the bar"
    );
}

#[test]
fn holding_dpad_repeats_brightness_steps_and_release_stops_it() {
    use crate::adjuster::{BRIGHTNESS_STEP, STEP_REPEAT_DELAY, STEP_REPEAT_INTERVAL};
    let mut world = World::default();
    let state = world.run(State::default(), speech_event("brightness"));
    let state = world.run(state, Input::Brightness(Some(40)));
    let state = world.run(state, pad_button(ButtonName::DpadUp, ButtonState::Pressed));
    let step = |count: u8| {
        Some(i32::from(
            40_u8.saturating_add(BRIGHTNESS_STEP.saturating_mul(count)),
        ))
    };
    let tick = |elapsed| Event::Tick { elapsed };
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), step(1));

    let state = world.event(
        state,
        tick(STEP_REPEAT_DELAY.saturating_sub(Duration::from_millis(1))),
    );
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), step(1));

    let state = world.event(state, tick(Duration::from_millis(1)));
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), step(2));

    let state = world.event(state, tick(STEP_REPEAT_INTERVAL.saturating_mul(2)));
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), step(4));

    let state = world.run(state, pad_button(ButtonName::DpadUp, ButtonState::Released));
    let state = world.event(state, tick(STEP_REPEAT_INTERVAL.saturating_mul(3)));
    assert_eq!(state.adjuster().map(crate::adjuster::Gauge::value), step(4));
}

#[test]
fn brightness_clamps_steps_at_bounds_and_east_reverts() {
    use crate::adjuster::{BRIGHTNESS_MAX, BRIGHTNESS_MIN};
    let last_brightness = |world: &World| {
        world.trace.iter().rev().find_map(|effect| {
            if let Effect::SetBrightness(level) = effect {
                Some(*level)
            } else {
                None
            }
        })
    };
    let mut world = World::default();
    let state = world.run(State::default(), speech_event("brightness"));
    let state = world.run(state, Input::Brightness(Some(98)));
    let state = tap_button(&mut world, state, ButtonName::DpadUp);
    assert_eq!(
        state.adjuster().map(crate::adjuster::Gauge::value),
        Some(i32::from(BRIGHTNESS_MAX))
    );
    let state = tap_button(&mut world, state, ButtonName::East);
    assert!(state.adjuster().is_none(), "back must close the adjuster");
    assert_eq!(last_brightness(&world), Some(98));

    let mut low_world = World::default();
    let low_state = low_world.run(State::default(), speech_event("brightness"));
    let low_state = low_world.run(low_state, Input::Brightness(Some(3)));
    let low_state = tap_button(&mut low_world, low_state, ButtonName::DpadDown);
    assert_eq!(
        low_state.adjuster().map(crate::adjuster::Gauge::value),
        Some(i32::from(BRIGHTNESS_MIN))
    );
    assert_eq!(
        low_state
            .adjuster()
            .map(crate::adjuster::Gauge::unit_label)
            .as_deref(),
        Some("brightness minimum")
    );
    let low_state = tap_button(&mut low_world, low_state, ButtonName::East);
    assert!(low_state.adjuster().is_none(), "back must close at lower bound");
    assert_eq!(last_brightness(&low_world), Some(3));
}

proptest! {
    #[test]
    fn brightness_steps_stay_clamped_and_back_restores_the_start(
        contexts in arbitrary_contexts(),
        start in 0_u8..=100,
        steps in prop::collection::vec(prop::bool::ANY, 1..25),
    ) {
        use crate::adjuster::{
            BRIGHTNESS_MAX, BRIGHTNESS_MIN, BrightnessPhrase, clamp_brightness, parse_brightness_phrase,
        };
        let mut world = World::default();
        let state = world.run(configured(contexts, "org.example.Editor"), speech_event("brightness"));
        let mut state = world.run(state, Input::Brightness(Some(start)));
        for brighter in steps {
            let button = if brighter { ButtonName::DpadUp } else { ButtonName::DpadDown };
            state = tap_button(&mut world, state, button);
            let gauge = state.adjuster().expect("gauge stays open during stepping");
            prop_assert!((i32::from(BRIGHTNESS_MIN)..=i32::from(BRIGHTNESS_MAX)).contains(&gauge.value()));
            let level = u8::try_from(gauge.value()).unwrap();
            prop_assert_eq!(parse_brightness_phrase(&gauge.unit_label()), Some(BrightnessPhrase::Set(level)));
        }
        world.trace.clear();
        let state = tap_button(&mut world, state, ButtonName::East);
        prop_assert!(state.adjuster().is_none());
        prop_assert!(world.trace.contains(&Effect::SetBrightness(clamp_brightness(start))));
    }
}

fn no_focus() -> Input {
    Input::Event {
        event: Event::Focus {
            app_id: None,
            title: String::new(),
        },
        elapsed: Duration::ZERO,
    }
}

fn desktop_action(effect: &Effect) -> bool {
    matches!(
        effect,
        Effect::Apply(_)
            | Effect::PluginAction(_)
            | Effect::Scroll { .. }
            | Effect::MovePointer { .. }
            | Effect::Click { .. }
            | Effect::Chord(_)
            | Effect::ConfirmSecret(_)
            | Effect::MouseMode(_)
    )
}

fn enter() -> Effect {
    Effect::Apply(Action::Key {
        key: KeyName::Enter,
        mods: Vec::new(),
    })
}

/// A passthrough game over a global context that maps South to Enter.
fn game(mut contexts: Vec<tehuti_protocol::Context>, virtual_pad: bool) -> State {
    let game = tehuti_protocol::parse_context(&format!(
        "app_id = 'org.example.Game'\nbuttons = {{}}\n[pad]\npassthrough = true\nvirtual = {virtual_pad}"
    ))
    .unwrap();
    contexts.insert(0, game);
    configured(contexts, "org.example.Game")
}

#[derive(Debug, Clone)]
enum GapInput {
    Button(ButtonName, ButtonState),
    Sticks(i16, i16),
    Tick(u64),
}

fn gap_input() -> impl Strategy<Value = GapInput> {
    let names = prop::sample::select(vec![
        ButtonName::South,
        ButtonName::East,
        ButtonName::North,
        ButtonName::West,
        ButtonName::LeftBumper,
        ButtonName::RightBumper,
        ButtonName::DpadUp,
        ButtonName::DpadDown,
    ]);
    prop_oneof![
        (names, any::<bool>()).prop_map(|(name, pressed)| GapInput::Button(
            name,
            if pressed {
                ButtonState::Pressed
            } else {
                ButtonState::Released
            }
        )),
        (-1000_i16..=1000, -1000_i16..=1000).prop_map(|(x, y)| GapInput::Sticks(x, y)),
        (0_u64..50).prop_map(GapInput::Tick),
    ]
}

fn drive(world: &mut World, state: State, input: &GapInput) -> State {
    match *input {
        GapInput::Button(name, button) => world.run(state, pad_button(name, button)),
        GapInput::Sticks(x, y) => {
            let state = world.run(
                state,
                Input::Sticks(Sticks {
                    left: (x, y),
                    right: (x, y),
                }),
            );
            world.run(
                state,
                Input::Tick {
                    elapsed: Duration::from_millis(10),
                },
            )
        }
        GapInput::Tick(millis) => world.run(
            state,
            Input::Tick {
                elapsed: Duration::from_millis(millis),
            },
        ),
    }
}

fn gap_millis(inputs: &[GapInput]) -> u64 {
    inputs
        .iter()
        .map(|input| match input {
            GapInput::Sticks(..) => 10,
            GapInput::Tick(millis) => *millis,
            GapInput::Button(..) => 0,
        })
        .sum()
}

proptest! {
    #[test]
    fn short_focus_gaps_never_turn_the_pad_into_a_desktop_pad(
        contexts in arbitrary_contexts(),
        virtual_pad in any::<bool>(),
        gaps in prop::collection::vec(prop::collection::vec(gap_input(), 0..12), 1..6),
    ) {
        let mut world = World::default();
        let mut state = game(contexts, virtual_pad);
        state = world.run(state, Input::Speech(SpeechInput::Available));
        world.trace.clear();
        for gap in gaps {
            prop_assume!(u128::from(gap_millis(&gap)) < FOCUS_GAP_GRACE.as_millis());
            state = world.run(state, no_focus());
            for input in &gap {
                state = drive(&mut world, state, input);
                prop_assert!(state.core().passthrough(), "the gap keeps the pad passed through");
                prop_assert_eq!(state.core().virtual_pad(), virtual_pad, "the virtual pad stays");
            }
            state = world.event(state, focus("org.example.Game"));
            prop_assert!(state.core().passthrough());
        }
        prop_assert!(!world.trace.iter().any(desktop_action), "no desktop action in a gap: {:?}", world.trace);
        prop_assert!(
            !world.trace.iter().any(|effect| matches!(effect, Effect::Handle(Event::Focus { .. }))),
            "a short gap never applies focus on no window"
        );
    }

    #[test]
    fn a_gap_past_the_grace_releases_held_buttons_then_gives_the_desktop_the_pad(
        contexts in arbitrary_contexts(),
        held in prop::sample::subsequence(vec![ButtonName::South, ButtonName::East, ButtonName::North, ButtonName::West], 1..4),
        extra in 0_u64..2000,
    ) {
        let mut world = World::default();
        let mut state = game(contexts, true);
        for name in &held {
            state = world.run(state, pad_button(*name, ButtonState::Pressed));
        }
        state = world.run(state, no_focus());
        state = world.run(state, Input::Tick { elapsed: Duration::from_millis(250) });
        prop_assert!(state.core().virtual_pad(), "inside the grace the game keeps the pad");
        world.trace.clear();
        state = world.run(state, Input::Tick { elapsed: FOCUS_GAP_GRACE.saturating_add(Duration::from_millis(extra)) });
        prop_assert!(!state.core().passthrough());
        prop_assert!(!state.core().virtual_pad(), "the virtual pad lets go of every held button");
        for name in &held {
            state = world.run(state, pad_button(*name, ButtonState::Released));
        }
        prop_assert!(!world.trace.iter().any(desktop_action), "held buttons release into nothing: {:?}", world.trace);
        let _state = world.run(state, pad_button(ButtonName::South, ButtonState::Pressed));
        prop_assert!(world.trace.contains(&enter()), "a fresh press is a desktop press");
    }

    #[test]
    fn without_passthrough_focus_applies_at_once_and_closing_changes_nothing(
        contexts in arbitrary_contexts(),
        apps in prop::collection::vec(prop::option::of(0_usize..5), 1..8),
        inputs in prop::collection::vec(gap_input(), 0..24),
    ) {
        let names: Vec<String> = contexts.iter().map(|context| context.app_id().to_owned()).collect();
        let mut plain = World::default();
        let mut closing = World::default();
        let mut plain_state = State::new(crate::State::with_contexts(contexts));
        let mut closing_state = plain_state.clone();
        for (index, app) in apps.iter().enumerate() {
            let app_id = app.and_then(|app| names.get(app).cloned());
            let focus = Event::Focus { app_id, title: String::new() };
            let before = plain.trace.len();
            plain_state = plain.event(plain_state, focus.clone());
            prop_assert!(plain.trace[before..].contains(&Effect::ResetSecretFocus), "focus applies at once");
            closing_state = closing.run(closing_state, Input::FocusedWindowClosed);
            closing_state = closing.event(closing_state, focus);
            for input in inputs.chunks(3).nth(index).unwrap_or_default() {
                plain_state = drive(&mut plain, plain_state, input);
                closing_state = drive(&mut closing, closing_state, input);
            }
        }
        prop_assert_eq!(&plain.trace, &closing.trace);
        prop_assert_eq!(plain_state, closing_state);
    }
}

#[test]
fn view_hold_takes_the_pad_back_during_a_gap_without_waiting_out_the_grace() {
    let mut world = World::default();
    let mut state = game(Vec::new(), true);
    state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(400),
        },
    );
    state = world.run(state, no_focus());
    state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(100),
        },
    );
    assert!(
        !state.core().passthrough(),
        "the takeback leaves after 100 ms of gap"
    );
    assert!(
        world.trace.contains(&Effect::Handle(no_window())),
        "the deferred focus applies at once"
    );
    world.trace.clear();
    state = world.run(state, pad_button(ButtonName::Select, ButtonState::Released));
    let _state = world.run(state, pad_button(ButtonName::South, ButtonState::Pressed));
    assert!(world.trace.contains(&enter()));
}

#[test]
fn focus_moving_to_another_window_during_a_gap_applies_at_once() {
    let editor = tehuti_protocol::parse_context("app_id = 'org.example.Editor'\n[buttons]").unwrap();
    let mut world = World::default();
    let mut state = game(vec![editor], true);
    state = world.run(state, no_focus());
    state = world.event(state, focus("org.example.Editor"));
    assert!(!state.core().passthrough());
    let _state = world.run(state, pad_button(ButtonName::South, ButtonState::Pressed));
    assert!(world.trace.contains(&enter()));
}

#[test]
fn closing_the_passthrough_window_hands_the_pad_back_at_once() {
    for close_first in [false, true] {
        let mut world = World::default();
        let mut state = game(Vec::new(), true);
        if close_first {
            state = world.run(state, Input::FocusedWindowClosed);
            state = world.run(state, no_focus());
        } else {
            state = world.run(state, no_focus());
            assert!(state.core().passthrough());
            state = world.run(state, Input::FocusedWindowClosed);
        }
        assert!(!state.core().passthrough(), "close_first = {close_first}");
        let _state = world.run(state, pad_button(ButtonName::South, ButtonState::Pressed));
        assert!(world.trace.contains(&enter()), "close_first = {close_first}");
    }
}

/// A passthrough launcher context that a window without its own app id inherits.
fn inherited_game() -> State {
    let launcher = tehuti_protocol::parse_context(
        "app_id = 'org.example.Launcher'\nbuttons = {}\n[pad]\npassthrough = true\nvirtual = true",
    )
    .unwrap();
    let mut core = crate::State::with_contexts(vec![launcher]);
    core.set_context_ancestors(None, vec!["org.example.Launcher".into()]);
    let core = crate::step(
        core,
        &Event::Focus {
            app_id: None,
            title: "Game".into(),
        },
    )
    .0;
    State::new(core)
}

#[test]
fn an_inherited_passthrough_context_ends_when_a_gap_expires_or_its_window_closes() {
    for close in [false, true] {
        let mut world = World::default();
        let mut state = inherited_game();
        assert!(state.core().passthrough(), "the window inherits passthrough");
        state = world.run(state, no_focus());
        assert!(state.core().passthrough(), "a gap keeps it");
        state = if close {
            world.run(state, Input::FocusedWindowClosed)
        } else {
            world.run(
                state,
                Input::Tick {
                    elapsed: FOCUS_GAP_GRACE,
                },
            )
        };
        assert!(!state.core().passthrough(), "close = {close}: no dead pad");
        let _state = world.run(state, pad_button(ButtonName::South, ButtonState::Pressed));
        assert!(world.trace.contains(&enter()), "close = {close}");
    }
}

#[test]
fn returning_to_a_window_without_an_app_id_ends_the_gap() {
    let mut world = World::default();
    let mut state = inherited_game();
    state = world.run(state, no_focus());
    state = world.event(
        state,
        Event::Focus {
            app_id: None,
            title: "Game".into(),
        },
    );
    state = world.run(
        state,
        Input::Tick {
            elapsed: FOCUS_GAP_GRACE,
        },
    );
    assert!(state.core().passthrough());
    assert!(!world.trace.contains(&Effect::Handle(no_window())));
}

#[test]
fn a_window_without_an_app_id_keeps_the_clipboard_after_a_gap_expires() {
    let mut world = World::default();
    let mut state = game(Vec::new(), true);
    state.core_mut().set_window_focused(true);
    state = world.event(
        state,
        Event::Focus {
            app_id: None,
            title: "Untagged".into(),
        },
    );
    state = world.run(
        state,
        Input::Tick {
            elapsed: FOCUS_GAP_GRACE,
        },
    );
    assert!(world.trace.contains(&Effect::Handle(no_window())));
    assert!(state.core().has_focused_window());
    state.core_mut().set_window_focused(false);
    assert!(!state.core().has_focused_window());
}

#[test]
fn idle_ticks_alone_end_a_gap_and_report_it_once() {
    let mut world = World::default();
    let mut state = game(Vec::new(), true);
    state = world.run(state, no_focus());
    for _ in 0..60 {
        state = world.run(
            state,
            Input::Tick {
                elapsed: Duration::from_millis(10),
            },
        );
    }
    assert!(!state.core().passthrough());
    let expired = world
        .trace
        .iter()
        .filter(|effect| **effect == Effect::FocusGapExpired)
        .count();
    assert_eq!(expired, 1);
}

#[test]
fn clock_reads_count_toward_the_grace() {
    let mut world = World::default();
    let state = game(Vec::new(), true);
    let state = world.run(state, no_focus());
    let (_state, effects) = step(state, Input::ClockRead(FOCUS_GAP_GRACE));
    assert!(effects.contains(&Effect::Handle(no_window())));
    assert!(effects.contains(&Effect::FocusGapExpired));
}

#[test]
fn a_button_pressed_again_after_the_grace_works_as_a_desktop_button() {
    let mut world = World::default();
    let mut state = game(Vec::new(), true);
    state = world.run(state, pad_button(ButtonName::South, ButtonState::Pressed));
    state = world.run(state, no_focus());
    state = world.run(
        state,
        Input::Tick {
            elapsed: FOCUS_GAP_GRACE,
        },
    );
    world.trace.clear();
    for button in [ButtonState::Pressed, ButtonState::Released, ButtonState::Pressed] {
        state = world.run(state, pad_button(ButtonName::South, button));
    }
    let enters = world.trace.iter().filter(|effect| **effect == enter()).count();
    assert_eq!(enters, 2, "the second press is not swallowed: {:?}", world.trace);
}

#[test]
fn an_overlay_taking_the_pad_during_a_gap_ends_it_at_once() {
    let mut world = World::default();
    let mut state = game(Vec::new(), true);
    state = world.run(state, Input::Speech(SpeechInput::Available));
    state = world.run(state, no_focus());
    world.trace.clear();
    state = world.run(state, speech_event("keyboard"));
    assert!(world.trace.contains(&Effect::Handle(no_window())));
    assert!(!state.core().passthrough());
}

#[test]
fn column_level_pad_y_opens_keyboard_in_every_context_but_app_level_passthrough_keeps_it() {
    for passthrough in [false, true] {
        for (columns, keyboard) in [
            (false, ""),
            (true, ""),
            (true, "[keyboard]\non_text_field = 'off'\nbutton = 'west'\n"),
        ] {
            let context = tehuti_protocol::parse_context(&format!(
                "app_id = 'org.example.Game'\nbuttons = {{}}\n{keyboard}[pad]\npassthrough = {passthrough}"
            ))
            .unwrap();
            let mut world = World::default();
            let mut state = configured(vec![context], "org.example.Game");
            if columns {
                state = tap_button(&mut world, state, ButtonName::Guide);
                assert_eq!(state.core().level(), crate::Level::Columns);
                state = world.run(
                    state,
                    Input::Tick {
                        elapsed: crate::guide_preview::GUIDE_PREVIEW_WINDOW,
                    },
                );
            }
            assert_eq!(state.core().passthrough(), passthrough && !columns);
            state = tap_button(&mut world, state, ButtonName::North);
            assert_eq!(
                state.keyboard().is_open(),
                columns,
                "passthrough = {passthrough}, columns = {columns}"
            );
        }
    }
}

fn launcher_row(name: &str) -> crate::launcher::Destination {
    crate::launcher::Destination {
        name: name.into(),
        extra_names: Vec::new(),
        keywords: Vec::new(),
        route: format!("{name} (app)"),
        open: false,
        focused: false,
        safety: crate::launcher::Safety::Launch,
        settings: false,
    }
}

fn launcher_event_series() -> impl Strategy<Value = Event> {
    prop_oneof![
        arbitrary_button(),
        prop::sample::select(vec!["open browser", "open browsr", "open editor", "open"]).prop_map(|text| {
            Event::Speech {
                text: Text::new(text.to_owned()).unwrap(),
            }
        }),
        prop::bool::ANY.prop_map(|down| Event::Button {
            name: if down {
                ButtonName::DpadDown
            } else {
                ButtonName::DpadUp
            },
            state: ButtonState::Pressed,
        }),
        (0_u64..4000).prop_map(|millis| Event::Tick {
            elapsed: Duration::from_millis(millis)
        }),
    ]
}

fn launcher_uses(trace: &[Effect]) -> Vec<&crate::launcher::Usage> {
    trace
        .iter()
        .filter_map(|effect| {
            if let Effect::LauncherUsed(usage) = effect {
                Some(usage)
            } else {
                None
            }
        })
        .collect()
}

proptest! {
    #[test]
    fn every_opened_launcher_logs_one_use_of_its_own_query(
        events in prop::collection::vec(launcher_event_series(), 0..40),
        contexts in arbitrary_contexts(),
        names in prop::sample::subsequence(vec!["Browser", "Browsers", "Editor", "Mail"], 0..=4),
    ) {
        let mut world = World {
            destinations: Some(names.into_iter().map(launcher_row).collect()),
            ..World::default()
        };
        let app = contexts[0].app_id().to_owned();
        let mut state = configured(contexts, &app);
        for event in events {
            state = world.run(state, Input::Event { event, elapsed: Duration::from_millis(16) });
        }
        let opened: Vec<_> = world
            .trace
            .iter()
            .filter_map(|effect| {
                if let Effect::OpenLauncher(request) = effect {
                    Some(request.query.clone())
                } else {
                    None
                }
            })
            .collect();
        let uses = launcher_uses(&world.trace);
        let still_open = usize::from(state.launcher().is_some());
        prop_assert_eq!(uses.len().checked_add(still_open), Some(opened.len()));
        for (usage, query) in uses.iter().zip(&opened) {
            prop_assert_eq!(&usage.query, query);
            if let crate::launcher::Ending::Chosen { rank } = usage.ending {
                prop_assert!(rank >= 1 && rank <= usage.candidates.len());
            }
        }
        let chosen = world.trace.iter().filter(|effect| matches!(effect, Effect::ChooseLauncher(_))).count();
        let logged_chosen = uses
            .iter()
            .filter(|usage| matches!(usage.ending, crate::launcher::Ending::Chosen { .. }))
            .count();
        prop_assert_eq!(chosen, logged_chosen);
    }
}

#[test]
fn the_invitation_logs_no_use() {
    let mut world = World::default();
    let state = State::new(crate::State::with_contexts(Vec::new()));
    let mut state = world.run(
        state,
        Input::Launcher(Box::new(crate::launcher::Launcher::invitation(Some("Record")))),
    );
    for name in [ButtonName::South, ButtonName::East] {
        state = world.event(
            state,
            Event::Button {
                name,
                state: ButtonState::Pressed,
            },
        );
    }
    drop(state);
    assert_eq!(launcher_uses(&world.trace), Vec::<&crate::launcher::Usage>::new());
}

fn stick_modifier_player(world: &mut World) -> State {
    let context = tehuti_protocol::parse_context(
        "app_id = 'org.example.Player'\n[buttons]\nnorth = { text = 'north' }\n[sticks]\nleft.up = { text = 'zoom', with = 'north' }\n",
    )
    .unwrap();
    let state = State::new(crate::State::with_contexts(vec![context]));
    world.event(state, focus("org.example.Player"))
}

#[test]
fn a_tapped_stick_modifier_replays_through_an_active_plugin() {
    for plugin_active in [false, true] {
        let mut world = World {
            plugin_active,
            ..World::default()
        };
        let state = stick_modifier_player(&mut world);
        world.trace.clear();
        let _tapped: State = tap_button(&mut world, state, ButtonName::North);
        let north = Effect::Apply(Action::Text {
            text: Text::new("north".into()).unwrap(),
        });
        assert_eq!(
            world.trace.contains(&north),
            !plugin_active,
            "the context fires only without a plugin"
        );
        assert_eq!(
            world
                .trace
                .iter()
                .any(|effect| matches!(effect, Effect::DispatchPlugin { route: true, .. })),
            plugin_active,
            "an active plugin routes the tap"
        );
    }
}

#[test]
fn the_open_keyboard_takes_a_face_button_before_stick_modifier_capture() {
    let mut world = World::default();
    let state = stick_modifier_player(&mut world);
    let state = world.run(state, Input::Speech(SpeechInput::Available));
    let state = with_open_keyboard(&mut world, state);
    let state = world.run(state, pad_button(ButtonName::North, ButtonState::Pressed));
    assert_eq!(state.core().held_stick_modifier(), None);
}

#[test]
fn an_active_plugin_gets_a_tapped_stick_modifier_as_press_then_release() {
    let mut world = World {
        plugin_active: true,
        ..World::default()
    };
    let player = stick_modifier_player(&mut world);
    world.trace.clear();
    let _tapped: State = tap_button(&mut world, player, ButtonName::North);
    let routed: Vec<ButtonState> = world
        .trace
        .iter()
        .filter_map(|effect| {
            if let Effect::DispatchPlugin {
                event:
                    Event::Button {
                        name: ButtonName::North,
                        state: half,
                    },
                route: true,
            } = effect
            {
                Some(*half)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(routed, vec![ButtonState::Pressed, ButtonState::Released]);
}

#[test]
fn an_unmapped_new_phrase_is_consumed_before_the_core_step() {
    let mut world = World::default();
    let state = configured(Vec::new(), "a");
    let _state = world.run(
        state,
        Input::Event {
            event: Event::Speech {
                text: Text::new("new thing".to_owned()).unwrap(),
            },
            elapsed: Duration::from_millis(16),
        },
    );
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::Apply(_)))
    );
}

#[test]
fn confirming_a_chosen_microphone_turns_it_off_and_again_turns_it_on() {
    let mut world = World::default();
    let state = open_input(&mut world);
    let state = world.run(
        state,
        Input::Microphones(vec![microphone("alsa_input.analog", "Built-in Audio")]),
    );
    let mut state = settings_button(&mut world, state, ButtonName::DpadDown);
    state = settings_button(&mut world, state, ButtonName::DpadDown);
    state = settings_button(&mut world, state, ButtonName::DpadRight);
    state = settings_button(&mut world, state, ButtonName::DpadRight);
    state = settings_button(&mut world, state, ButtonName::South);
    world.trace.clear();
    let state = settings_button(&mut world, state, ButtonName::South);
    assert_eq!(
        input_effects(&world),
        vec![
            Effect::SettingsMicrophoneEnabled {
                name: "alsa_input.analog".into(),
                enabled: false
            },
            Effect::SettingsMicrophone(MicrophoneChoice::All)
        ]
    );
    assert!(!state.settings().input.microphone_enabled("alsa_input.analog"));
    world.trace.clear();
    let state = settings_button(&mut world, state, ButtonName::South);
    assert_eq!(
        input_effects(&world),
        vec![Effect::SettingsMicrophoneEnabled {
            name: "alsa_input.analog".into(),
            enabled: true
        }]
    );
    assert!(state.settings().input.microphone_enabled("alsa_input.analog"));
}

#[test]
fn restored_off_microphones_stay_off_until_turned_on() {
    let mut world = World::default();
    let state = world.run(
        State::default(),
        Input::InputChoices {
            speech_engine: SpeechEngine::Whisper,
            controller: ControllerChoice::Auto,
            microphone: MicrophoneChoice::All,
            disabled_controllers: Vec::new(),
            disabled_microphones: vec!["alsa_input.analog".into()],
        },
    );
    assert!(!state.settings().input.microphone_enabled("alsa_input.analog"));
    assert!(state.settings().input.microphone_enabled("other"));
}

#[test]
fn a_microphone_that_shares_a_controller_name_is_reachable_by_voice() {
    let mut world = World::default();
    let state = open_input(&mut world);
    let state = world.run(state, Input::Controllers(vec!["Atlas".into()]));
    let mut state = world.run(state, Input::Microphones(vec![microphone("node.atlas", "Atlas")]));
    for (phrase, controller_on, microphone_on) in [
        ("Atlas off", false, true),
        ("Atlas mic off", false, false),
        ("Atlas on", true, false),
        ("Atlas mic on", true, true),
    ] {
        state = say(&mut world, state, phrase);
        let input = &state.settings().input;
        assert_eq!(input.controller_enabled("Atlas"), controller_on, "{phrase}");
        assert_eq!(input.microphone_enabled("node.atlas"), microphone_on, "{phrase}");
    }
}

#[test]
fn a_microphone_name_ending_in_mic_keeps_its_plain_meaning() {
    let mut world = World::default();
    let state = open_input(&mut world);
    let state = world.run(
        state,
        Input::Microphones(vec![microphone("one", "Desk"), microphone("two", "Desk Mic")]),
    );
    let state = say(&mut world, state, "Desk Mic off");
    assert!(state.settings().input.microphone_enabled("one"));
    assert!(!state.settings().input.microphone_enabled("two"));
}

proptest! {
    #[test]
    fn every_controller_and_microphone_is_reachable_by_its_spoken_name(
        pads in prop::collection::btree_set("[A-Z][a-z]{2,8}( [A-Z][a-z]{2,8})?", 1..4),
        mut mics in prop::collection::btree_set("[A-Z][a-z]{2,8}( [0-9]{1,2})?", 1..4),
    ) {
        let mut world = World::default();
        mics.extend(pads.first().cloned());
        let state = world.run(State::default(), Input::Controllers(pads.iter().cloned().map(ControllerInfo::from).collect()));
        let state = world.run(
            state,
            Input::Microphones(mics.iter().map(|name| microphone(&format!("node.{name}"), name)).collect()),
        );
        let state = settings_event(&mut world, state, Event::Speech { text: Text::new("Pop the hood.".into()).unwrap() });
        let state = settings_button(&mut world, state, ButtonName::DpadDown);
        let mut state = settings_button(&mut world, state, ButtonName::South);
        for pad in &state.settings().input.controllers.clone() {
            world.trace.clear();
            state = say(&mut world, state, &format!("{} off", pad.spoken_name()));
            prop_assert_eq!(input_effects(&world).len(), 1);
            prop_assert!(!state.settings().input.controller_enabled(&pad.key));
        }
        for mic in &state.settings().input.microphones.clone() {
            world.trace.clear();
            let name = mic.spoken_name();
            let shared = state.settings().input.controllers.iter()
                .any(|pad| [pad.spoken_name(), tehuti_protocol::normalize_phrase(&pad.name)].contains(&name));
            state = say(&mut world, state, &format!("{name}{} off", if shared { " mic" } else { "" }));
            prop_assert!(!input_effects(&world).is_empty());
            prop_assert!(!state.settings().input.microphone_enabled(&mic.name));
        }
    }
}

proptest! {
    #[test]
    fn equal_refresh_rates_show_once_and_keep_the_active_mode(
        rates in prop::collection::vec(prop::sample::select(vec!["60", "119", "120", "144"]), 1..9),
        current in 0_usize..9,
    ) {
        let mut world = World::default();
        let modes: Vec<String> = rates.iter().map(|rate| format!("1920x1080@{rate}")).collect();
        let current = current.min(modes.len().saturating_sub(1));
        let state = open_display_with(&mut world, modes.clone(), current);
        let shown = state.settings().refresh_modes(0);
        let labels: Vec<&str> = shown.iter().map(|index| modes[*index].as_str()).collect();
        let mut unique = labels.clone();
        unique.sort_unstable();
        unique.dedup();
        prop_assert_eq!(unique.len(), labels.len(), "no rate appears twice");
        let mut every: Vec<&str> = modes.iter().map(String::as_str).collect();
        every.sort_unstable();
        every.dedup();
        prop_assert_eq!(unique, every, "every rate still shows");
        prop_assert!(shown.contains(&current), "the active mode keeps its tile");
    }
}

#[test]
fn tiles_pick_their_drawing_from_the_device_name() {
    let kind = |name: &str| ControllerInfo::from(name).kind();
    assert_eq!(kind("Microsoft Xbox One Controller"), PadKind::Xbox);
    assert_eq!(kind("Wireless Controller"), PadKind::PlayStation);
    assert_eq!(kind("Nintendo Switch Pro Controller"), PadKind::Switch);
    assert_eq!(kind("Elite"), PadKind::Generic);
    let mic = |name: &str, description: &str| microphone(name, description).kind();
    assert_eq!(mic("bluez_input.AA", "Headset"), MicKind::Headset);
    assert_eq!(mic("alsa_input.usb-Desk_Mic-00", "Desk Mic"), MicKind::Usb);
    assert_eq!(
        mic("alsa_input.pci-0000_00_1f.3.analog-stereo", "Built-in Audio"),
        MicKind::Builtin
    );
    assert_eq!(mic("rtp-source", "Living room stream"), MicKind::Network);
    assert_eq!(mic("phone-1", "Phone mic"), MicKind::Phone);
    assert_eq!(mic("other", "Other"), MicKind::Generic);
}

#[test]
fn an_audiorelay_source_is_labelled_with_its_connection() {
    let mut relay = microphone("audiorelay-mic", "Phone One");
    relay.relay = Some(RelayState::Connected);
    let state = InputSettings {
        microphones: vec![relay.clone(), microphone("alsa_input.desk", "Desk")],
        ..InputSettings::default()
    };
    let label = |name: &str| state.microphone_tile_label(&MicrophoneChoice::Named(name.into()));
    assert_eq!(label("audiorelay-mic"), "AUDIORELAY");
    assert_eq!(label("alsa_input.desk"), "DESK");
    assert_eq!(relay.caption(), "CONNECTED");
    relay.relay = Some(RelayState::Waiting);
    assert_eq!(relay.caption(), "WAITING");
    assert_eq!(microphone("x", "Desk Mic").caption(), "desk mic");
}

#[test]
fn a_late_host_list_adds_a_row_and_confirm_connects() {
    let mut world = World::default();
    let state = open_input(&mut world);
    let mut state = world.run(state, Input::RemoteHosts(vec!["desk".into(), "laptop".into()]));
    assert_eq!(state.settings().input.rows()[REMOTE_ROW], 2);
    while state.settings().input.focus.row != REMOTE_ROW {
        state = settings_button(&mut world, state, ButtonName::DpadDown);
    }
    world.trace.clear();
    let _state = settings_button(&mut world, state, ButtonName::South);
    assert!(
        world
            .trace
            .contains(&Effect::ConnectRemoteMicrophone { host: "desk".into() })
    );
}

#[test]
fn the_input_page_sorts_listed_nodes_and_marks_unlisted_ones_gone() {
    use crate::audio_source::{Presence, SourceKind};
    let input = InputSettings {
        microphones: vec![
            microphone("alsa_input.usb", "USB Mic"),
            microphone("alsa_output.analog.monitor", "Monitor of Speakers"),
        ],
        ..InputSettings::default()
    };
    assert_eq!(input.audio_source("alsa_input.usb").kind, SourceKind::Microphone);
    assert!(input.audio_source("alsa_output.analog.monitor").kind.loops_back());
    assert_eq!(input.audio_source("unplugged").presence, Presence::Gone);
}

#[test]
fn a_pad_with_no_saved_choice_is_on_with_no_own_button() {
    let state = State::default();
    let input = &state.settings().input;
    assert!(input.pads.is_empty());
    assert!(input.controller_enabled("Xbox Controller"));
    assert_eq!(input.pad_settings("Xbox Controller").push_to_talk, None);
}

#[test]
fn saved_off_pads_and_buttons_land_in_one_settings_entry_per_pad() {
    let mut world = World::default();
    let state = world.run(
        State::default(),
        Input::InputChoices {
            speech_engine: SpeechEngine::Whisper,
            controller: ControllerChoice::Auto,
            microphone: MicrophoneChoice::All,
            disabled_controllers: vec!["pad-a".into()],
            disabled_microphones: Vec::new(),
        },
    );
    let state = world.run(
        state,
        Input::ControllerBindings(
            [
                ("pad-a".to_owned(), ButtonName::Start),
                ("pad-b".to_owned(), ButtonName::Record),
            ]
            .into(),
        ),
    );
    let input = &state.settings().input;
    assert_eq!(input.pads.len(), 2);
    assert!(!input.controller_enabled("pad-a"));
    assert_eq!(input.pad_settings("pad-a").push_to_talk, Some(ButtonName::Start));
    assert!(input.controller_enabled("pad-b"));
    assert_eq!(input.pad_settings("pad-b").push_to_talk, Some(ButtonName::Record));
    assert_eq!(input.disabled_controllers(), vec!["pad-a".to_owned()]);
    assert_eq!(input.controller_bindings().len(), 2);
}

#[test]
fn an_old_format_pad_file_loads_and_saves_with_the_same_settings() {
    use std::collections::BTreeSet;
    let mut world = World::default();
    // The old files: a disabled list in insertion order with a duplicate, bindings apart.
    let old_disabled = vec!["pad-b".to_owned(), "pad-a".to_owned(), "pad-b".to_owned()];
    let old_bindings: std::collections::BTreeMap<String, ButtonName> = [
        ("pad-c".to_owned(), ButtonName::Start),
        ("pad-a".to_owned(), ButtonName::Record),
    ]
    .into();
    let state = world.run(
        State::default(),
        Input::InputChoices {
            speech_engine: SpeechEngine::Whisper,
            controller: ControllerChoice::Auto,
            microphone: MicrophoneChoice::All,
            disabled_controllers: old_disabled.clone(),
            disabled_microphones: Vec::new(),
        },
    );
    let state = world.run(state, Input::ControllerBindings(old_bindings.clone()));
    let input = &state.settings().input;
    let saved_disabled: BTreeSet<_> = input.disabled_controllers().into_iter().collect();
    assert_eq!(saved_disabled, old_disabled.into_iter().collect::<BTreeSet<_>>());
    assert_eq!(input.controller_bindings(), old_bindings);
}

#[test]
fn restoring_clears_what_the_saved_files_no_longer_hold() {
    let mut world = World::default();
    let state = world.run(
        State::default(),
        Input::ControllerBindings([("pad-a".to_owned(), ButtonName::Start)].into()),
    );
    let state = world.run(
        state,
        Input::ControllerBindings(std::collections::BTreeMap::new()),
    );
    assert!(state.settings().input.pads.is_empty());
}

#[test]
fn update_marker_appears_for_newer_release_and_clears_after_update() {
    use crate::update::{Outcome, ReleaseInfo};
    let mut world = World::default();
    let state = State::default();
    assert!(
        !state.core().bar().update_marker(),
        "no marker before a newer release is known"
    );
    let state = world.run(
        state,
        Input::ReleaseInfo(ReleaseInfo {
            installed: Some("v0.148.2".into()),
            previous: None,
            available: Some("v0.149.0".into()),
        }),
    );
    assert!(
        state.core().bar().update_marker(),
        "a newer release marks the bar"
    );
    assert!(state.settings().updates.marked(), "and the Updates tab");
    let state = world.run(state, speech_event("Update"));
    assert_eq!(state.settings().page, crate::dispatch::Page::Updates);
    assert_eq!(state.settings().updates.row, crate::dispatch::UpdatesRow::Install);
    assert!(
        state.update_confirmation_text().is_none(),
        "the phrase opens the page, not a confirmation"
    );
    let state = tap_button(&mut world, state, ButtonName::South);
    let prompt = state
        .update_confirmation_text()
        .expect("Install opens confirmation");
    assert!(
        prompt.contains("UPDATE TO V0.149.0?"),
        "confirmation names the target release: {prompt}"
    );
    assert!(
        !world.trace.contains(&Effect::ApplyUpdate),
        "the press that opened confirmation never applies the update"
    );
    let state = tap_button(&mut world, state, ButtonName::South);
    assert!(
        world.trace.contains(&Effect::ApplyUpdate),
        "a fresh Confirm applies the update"
    );
    let state = world.run(
        state,
        Input::UpdateFinished(Outcome::Updated {
            installed: Some("v0.149.0".into()),
            previous: Some("v0.148.2".into()),
        }),
    );
    assert!(!state.core().bar().update_marker(), "marker clears after update");
    assert_eq!(state.settings().updates.previous.as_deref(), Some("v0.148.2"));
    assert!(
        state.settings().updates.restart_ready,
        "the new binary waits for a restart"
    );
}

#[test]
fn confirming_update_never_sends_enter_to_the_focused_app() {
    let mut world = World::default();
    let state = configured(Vec::new(), "app");
    let state = world.run(
        state,
        Input::ReleaseInfo(crate::update::ReleaseInfo {
            installed: Some("v0.148.2".into()),
            previous: None,
            available: Some("v0.149.0".into()),
        }),
    );
    let state = world.run(state, speech_event("update"));
    let state = tap_button(&mut world, state, ButtonName::South);
    world.trace.clear();
    let _state = tap_button(&mut world, state, ButtonName::South);
    assert!(world.trace.contains(&Effect::ApplyUpdate));
    assert!(!world.trace.contains(&enter()));
}

#[test]
fn back_cancels_update_confirmation() {
    use crate::update::ReleaseInfo;
    let mut world = World::default();
    let state = world.run(
        State::default(),
        Input::ReleaseInfo(ReleaseInfo {
            installed: Some("v0.148.2".into()),
            previous: None,
            available: Some("v0.149.0".into()),
        }),
    );
    let state = world.run(state, speech_event("Update"));
    let state = tap_button(&mut world, state, ButtonName::South);
    assert!(
        state.update_confirmation_text().is_some(),
        "Install opens confirmation"
    );
    world.trace.clear();
    let state = tap_button(&mut world, state, ButtonName::East);
    assert!(
        state.update_confirmation_text().is_none(),
        "Back cancels update confirmation"
    );
    assert!(
        !world.trace.contains(&Effect::ApplyUpdate),
        "cancelling never applies an update"
    );
    let state = tap_button(&mut world, state, ButtonName::South);
    assert!(
        state.update_confirmation_text().is_some(),
        "the first A after cancel opens Install again"
    );
}

#[test]
fn voice_previous_version_cannot_be_shadowed_and_requires_confirmation() {
    use crate::update::ReleaseInfo;
    let context = tehuti_protocol::parse_context(
        "app_id = 'app'\n[speech]\n'previous version' = { text = 'wrong' }\n'update' = { text = 'wrong' }\n",
    )
    .expect("valid context");
    let mut world = World::default();
    let state = configured(vec![context], "app");
    let state = world.run(
        state,
        Input::ReleaseInfo(ReleaseInfo {
            installed: Some("v0.148.2".into()),
            previous: Some("v0.148.1".into()),
            available: None,
        }),
    );
    world.trace.clear();
    let state = world.run(state, speech_event("previous version"));
    assert_eq!(
        state.settings().updates.row,
        crate::dispatch::UpdatesRow::PreviousVersion,
        "voice previous version opens the Updates page on its row"
    );
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::Apply(Action::Text { .. }))),
        "context mapping cannot shadow system phrase"
    );
    let state = tap_button(&mut world, state, ButtonName::South);
    assert!(
        !world.trace.contains(&Effect::ApplyRollback),
        "rollback waits for a second Confirm"
    );
    let state = tap_button(&mut world, state, ButtonName::South);
    assert!(
        world.trace.contains(&Effect::ApplyRollback),
        "second Confirm starts rollback"
    );

    world.trace.clear();
    let _state = world.run(state, speech_event("update"));
    assert!(
        world.trace.contains(&Effect::Apply(Action::Text {
            text: Text::new("wrong".into()).unwrap()
        })),
        "context update mapping takes precedence even while rollback runs"
    );
}

#[test]
fn settings_updates_previous_version_row_requires_confirmation() {
    use crate::update::ReleaseInfo;
    let mut world = World::default();
    let state = settings_event(
        &mut world,
        State::default(),
        Event::Speech {
            text: Text::new("Pop the hood.".into()).unwrap(),
        },
    );
    let state = world.run(
        state,
        Input::ReleaseInfo(ReleaseInfo {
            installed: Some("v0.148.2".into()),
            previous: Some("v0.148.1".into()),
            available: None,
        }),
    );
    let mut state = state;
    for _ in 0..4 {
        state = settings_button(&mut world, state, ButtonName::DpadDown);
    }
    assert_eq!(
        state.settings().category,
        Category::Updates,
        "stepping stops at Updates"
    );
    let mut state = settings_button(&mut world, state, ButtonName::South);
    for _ in 0..4 {
        state = settings_button(&mut world, state, ButtonName::DpadDown);
    }
    assert_eq!(
        state.settings().updates.row,
        crate::dispatch::UpdatesRow::PreviousVersion
    );
    world.trace.clear();
    let state = settings_button(&mut world, state, ButtonName::South);
    assert!(
        state.settings().updates.pending.is_some(),
        "first Confirm enters rollback confirmation"
    );
    assert!(
        !world.trace.contains(&Effect::ApplyRollback),
        "rollback waits for confirmation"
    );
    let state = settings_button(&mut world, state, ButtonName::East);
    assert!(
        state.settings().updates.pending.is_none() && state.settings().open,
        "Back cancels rollback confirmation without closing Settings"
    );
    let state = settings_button(&mut world, state, ButtonName::South);
    let state = settings_button(&mut world, state, ButtonName::South);
    assert!(
        world.trace.contains(&Effect::ApplyRollback),
        "second Confirm starts rollback"
    );
    assert!(
        !state.settings().open,
        "Settings closes after confirming rollback"
    );
}

#[test]
fn repeated_failed_starts_offer_rollback_above_launcher_invitation() {
    use crate::update::ReleaseInfo;
    let mut world = World::default();
    let launcher = crate::launcher::Launcher::new(
        "notes",
        vec![crate::launcher::Destination {
            name: "Notes".into(),
            extra_names: Vec::new(),
            keywords: Vec::new(),
            route: "book".into(),
            open: false,
            focused: false,
            safety: crate::launcher::Safety::Launch,
            settings: false,
        }],
        Some(1000),
    );
    let state = world.run(State::default(), Input::Launcher(Box::new(launcher)));
    let state = world.run(
        state,
        Input::ReleaseInfo(ReleaseInfo {
            installed: Some("v0.148.2".into()),
            previous: Some("v0.148.1".into()),
            available: None,
        }),
    );
    let state = world.run(state, Input::OfferRollback);
    let prompt = state
        .update_confirmation_text()
        .expect("failed starts auto-offer rollback");
    assert!(
        prompt.contains("REPEATED FAILED STARTS") && prompt.contains("PREVIOUS VERSION V0.148.1?"),
        "auto-offer prompt explains the reason and names the version: {prompt}"
    );
    world.trace.clear();
    let _state = tap_button(&mut world, state, ButtonName::South);
    assert!(
        world.trace.contains(&Effect::ApplyRollback),
        "Confirm accepts the auto-offered rollback"
    );
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::ChooseLauncher(_))),
        "launcher invitation beneath never steals Confirm"
    );
}

#[test]
fn guide_dpad_chords_outrank_dpad_talk_buttons_outside_passthrough() {
    use crate::ownership::{Owner, Phase, Why};
    use tehuti_protocol::LayoutAction;

    for (button, action) in [
        (ButtonName::DpadUp, LayoutAction::FocusWorkspaceUp),
        (ButtonName::DpadDown, LayoutAction::FocusWorkspaceDown),
        (ButtonName::DpadLeft, LayoutAction::FocusColumnLeft),
        (ButtonName::DpadRight, LayoutAction::FocusColumnRight),
    ] {
        let mut state = configured(Vec::new(), "app");
        state.core_mut().set_controller_push_to_talk(Some(button));
        let mut world = World {
            plugin_active: true,
            ..World::default()
        };
        state = world.run(state, Input::Speech(SpeechInput::Available));
        state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
        assert_eq!(
            crate::ownership::owner(&state.core().ownership_view(true), button, Phase::Pressed),
            Owner::Tehuti(Why::GuideDpadChord),
        );
        world.trace.clear();
        state = world.run(state, pad_button(button, ButtonState::Pressed));
        assert!(world.trace.contains(&Effect::Apply(Action::Layout { action })));
        assert!(!world.trace.iter().any(|effect| matches!(
            effect,
            Effect::SpeechCommand(_)
                | Effect::DispatchPlugin {
                    event: Event::Button { .. },
                    ..
                }
        )));
        world.trace.clear();
        state = world.run(state, pad_button(button, ButtonState::Released));
        let _state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
        assert!(!world.trace.iter().any(|effect| matches!(
            effect,
            Effect::SpeechCommand(_)
                | Effect::Apply(_)
                | Effect::DispatchPlugin {
                    event: Event::Button { .. },
                    ..
                }
        )));
    }
}

#[test]
fn passthrough_talk_ownership_matches_dispatch_on_press_and_release() {
    use crate::ownership::{Owner, Phase, TalkSource};

    for guide in [false, true] {
        for button in [ButtonName::LeftBumper, ButtonName::Record, ButtonName::DpadUp] {
            let context =
                tehuti_protocol::parse_context("app_id = 'app'\n[buttons]\n[pad]\npassthrough = true")
                    .unwrap();
            let mut state = configured(vec![context], "app");
            state.core_mut().set_controller_push_to_talk(Some(button));
            let mut world = World {
                plugin_active: true,
                ..World::default()
            };
            state = world.run(state, Input::Speech(SpeechInput::Available));
            if guide {
                state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
            }
            world.trace.clear();
            for (phase, button_state, expected_command) in [
                (
                    Phase::Pressed,
                    ButtonState::Pressed,
                    SpeechEffect::Start { session: 0 },
                ),
                (
                    Phase::Released,
                    ButtonState::Released,
                    SpeechEffect::Stop {
                        session: 0,
                        transcribe: true,
                    },
                ),
            ] {
                assert_eq!(
                    crate::ownership::owner(&state.core().ownership_view(true), button, phase),
                    Owner::Talk(TalkSource::Controller),
                );
                let input = match phase {
                    Phase::Pressed => pad_button(button, button_state),
                    Phase::Released => held_long_enough_to_talk(button, button_state),
                };
                state = world.run(state, input);
                let commands: Vec<_> = world
                    .trace
                    .iter()
                    .filter(|effect| matches!(effect, Effect::SpeechCommand(_)))
                    .collect();
                assert_eq!(commands, [&Effect::SpeechCommand(expected_command)]);
                assert!(
                    !world
                        .trace
                        .iter()
                        .any(|effect| matches!(effect, Effect::Apply(_) | Effect::DispatchPlugin { .. }))
                );
                world.trace.clear();
            }
        }
    }
}

fn ticked(world: &mut World, state: State, elapsed: Duration) -> State {
    world.run(state, Input::Tick { elapsed })
}

fn toggles_mute(world: &World) -> bool {
    world.trace.contains(&Effect::ToggleMute)
}

#[test]
fn a_guide_press_draws_the_chords_immediately() {
    let mut world = World::default();
    let state = configured(Vec::new(), "app");
    assert_eq!(state.core().guide_preview(), None);
    let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
    assert_eq!(
        state.core().guide_preview(),
        Some(crate::guide_preview::ChordSet::guide(false, false))
    );
}

#[test]
fn a_guide_tap_keeps_the_preview_visible_during_the_release_window() {
    let mut world = World::default();
    let state = configured(Vec::new(), "app");
    let state = tap_button(&mut world, state, ButtonName::Guide);
    assert!(state.core().guide_preview().is_some());
    let state = ticked(&mut world, state, Duration::from_millis(3999));
    assert!(state.core().guide_preview().is_some());
    let state = ticked(&mut world, state, Duration::from_millis(1));
    assert_eq!(state.core().guide_preview(), None);
}

#[test]
fn a_face_button_in_the_window_after_a_guide_tap_runs_its_chord_and_undoes_the_level_switch() {
    let mut world = World::default();
    let state = configured(Vec::new(), "app");
    let state = tap_button(&mut world, state, ButtonName::Guide);
    assert!(state.core().guide_preview().is_some());
    let state = ticked(&mut world, state, Duration::from_millis(3999));
    world.trace.clear();
    let state = world.run(state, pad_button(ButtonName::West, ButtonState::Pressed));
    assert!(toggles_mute(&world));
    assert_eq!(state.core().guide_preview(), None);
    assert_eq!(state.core().level(), crate::Level::App);
    world.trace.clear();
    let state = world.run(state, pad_button(ButtonName::West, ButtonState::Released));
    assert!(
        world
            .trace
            .iter()
            .all(|effect| !matches!(effect, Effect::Apply(_)))
    );
    assert_eq!(state.core().guide_preview(), None);
}

#[test]
fn the_released_preview_stays_visible_for_four_seconds() {
    let mut world = World::default();
    let state = configured(Vec::new(), "app");
    let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
    let state = ticked(&mut world, state, Duration::from_millis(400));
    let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
    let state = ticked(&mut world, state, Duration::from_millis(3999));
    assert!(state.core().guide_preview().is_some());
    let state = ticked(&mut world, state, Duration::from_millis(1));
    assert_eq!(state.core().guide_preview(), None);
}

#[test]
fn a_face_button_or_stick_move_closes_the_released_preview() {
    for input in [
        pad_button(ButtonName::North, ButtonState::Pressed),
        pad_button(ButtonName::East, ButtonState::Pressed),
        pad_button(ButtonName::South, ButtonState::Pressed),
        pad_button(ButtonName::West, ButtonState::Pressed),
        Input::Sticks(Sticks {
            left: (1000, 0),
            right: (0, 0),
        }),
        Input::Sticks(Sticks {
            left: (0, 0),
            right: (0, 1000),
        }),
    ] {
        let mut world = World::default();
        let state = configured(Vec::new(), "app");
        let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
        let state = ticked(&mut world, state, Duration::from_millis(400));
        let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
        assert!(state.core().guide_preview().is_some());
        let state = world.run(state, input);
        assert_eq!(state.core().guide_preview(), None);
    }
}

#[test]
fn a_second_guide_press_in_the_window_draws_the_chords_again() {
    let mut world = World::default();
    let state = configured(Vec::new(), "app");
    let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
    let state = ticked(&mut world, state, Duration::from_millis(400));
    let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
    let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
    assert!(state.core().guide_preview().is_some());
}

#[test]
fn the_window_running_out_hides_the_preview_with_no_action() {
    let mut world = World::default();
    let state = configured(Vec::new(), "app");
    let state = tap_button(&mut world, state, ButtonName::Guide);
    let state = ticked(&mut world, state, crate::guide_preview::GUIDE_PREVIEW_WINDOW);
    assert_eq!(state.core().guide_preview(), None);
    assert_eq!(state.core().level(), crate::Level::Columns);
    world.trace.clear();
    let _state = tap_button(&mut world, state, ButtonName::West);
    assert!(!toggles_mute(&world));
}

#[test]
fn holding_guide_still_opens_the_system_menu_and_hides_the_preview() {
    let mut world = World::default();
    let state = configured(Vec::new(), "app");
    let state = hold_guide(&mut world, state);
    assert!(state.core().menu().is_some());
    assert_eq!(state.core().guide_preview(), None);
    assert_eq!(state.core().level(), crate::Level::App);
}

#[test]
fn a_chord_with_guide_held_runs_once_and_switches_no_level() {
    let mut world = World::default();
    let state = configured(Vec::new(), "app");
    let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
    world.trace.clear();
    let state = tap_button(&mut world, state, ButtonName::West);
    assert_eq!(
        world
            .trace
            .iter()
            .filter(|effect| **effect == Effect::ToggleMute)
            .count(),
        1
    );
    assert_eq!(state.core().guide_preview(), None);
    let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
    let state = ticked(&mut world, state, crate::GUIDE_TAP_WINDOW);
    assert_eq!(state.core().level(), crate::Level::App);
    assert_eq!(state.core().menu(), None);
}

#[test]
fn another_button_hides_the_preview_and_routes_as_usual() {
    let mut world = World::default();
    let state = configured(Vec::new(), "app");
    let state = tap_button(&mut world, state, ButtonName::Guide);
    world.trace.clear();
    let state = world.run(state, pad_button(ButtonName::LeftBumper, ButtonState::Pressed));
    assert_eq!(state.core().guide_preview(), None);
    assert!(world.trace.contains(&Effect::Apply(Action::Layout {
        action: tehuti_protocol::LayoutAction::FocusColumnLeft
    })));
}

#[test]
fn an_empty_slot_in_the_window_closes_the_preview_without_reaching_the_app() {
    let mut world = World::default();
    let state = configured(Vec::new(), "app");
    let state = tap_button(&mut world, state, ButtonName::Guide);
    world.trace.clear();
    let state = tap_button(&mut world, state, ButtonName::South);
    assert_eq!(state.core().guide_preview(), None);
    assert!(
        world
            .trace
            .iter()
            .all(|effect| !matches!(effect, Effect::Apply(_)))
    );
}

#[test]
fn the_preview_shows_live_mute_state() {
    let mut world = World::default();
    let state = configured(Vec::new(), "app");
    let state = world.run(state, Input::AudioMuted(Some(true)));
    let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
    let state = ticked(&mut world, state, Duration::from_millis(400));
    let preview = state.core().guide_preview().unwrap();
    assert_eq!(
        preview.slot(ButtonName::West).map(|slot| slot.symbol),
        Some(crate::guide_preview::ChordSymbol::SpeakerMuted)
    );
}

#[test]
fn focused_and_global_contexts_can_override_update() {
    for app_id in ["app", "*"] {
        let context = tehuti_protocol::parse_context(&format!(
            "app_id = '{app_id}'\n[speech]\nupdate = {{ text = 'context update' }}\n"
        ))
        .unwrap();
        let mut world = World::default();
        let state = world.run(
            configured(vec![context], "app"),
            Input::ReleaseInfo(crate::update::ReleaseInfo {
                installed: Some("v1".into()),
                previous: None,
                available: Some("v2".into()),
            }),
        );
        let state = world.run(state, speech_event("update"));
        assert!(state.update_confirmation_text().is_none());
        assert!(world.trace.contains(&Effect::Apply(Action::Text {
            text: Text::new("context update".into()).unwrap()
        })));
        assert!(!world.trace.contains(&Effect::ApplyUpdate));
    }
}

#[test]
fn a_yes_no_choice_owns_the_pad_over_the_keyboard_and_answers_by_role() {
    use crate::choice::{Choice, Entry, Outcome};
    for family in [
        crate::pad::PadFamily::Letters,
        crate::pad::PadFamily::Symbols,
        crate::pad::PadFamily::Nintendo,
    ] {
        for (role, answer) in [(crate::pad::Role::Confirm, 0), (crate::pad::Role::Back, 1)] {
            let mut world = World::default();
            let mut state = State::default();
            state.core_mut().set_pad_family(family);
            state = world.run(state, speech_event("keyboard"));
            state = world.run(
                state,
                Input::Choice(Box::new(Choice::yes_no(
                    "Close the window?",
                    Entry::new("Close"),
                    Entry::new("Keep"),
                ))),
            );
            world.trace.clear();
            state = tap_button(&mut world, state, family.button(role));
            assert_eq!(
                state.choice().map(crate::choice::Open::outcome),
                Some(Outcome::Picked(answer)),
                "{role:?} on {family:?}"
            );
            assert!(state.keyboard().is_open(), "the keyboard stays open below");
            assert!(
                !world.trace.iter().any(|effect| matches!(
                    effect,
                    Effect::Apply(_) | Effect::Chord(_) | Effect::ConfirmSecret(_)
                )),
                "choice presses and releases stay above lower layers"
            );
        }
    }
}

#[test]
fn a_choice_cancels_when_a_passthrough_context_owns_the_pad() {
    let mut world = World::default();
    let context =
        tehuti_protocol::parse_context("app_id = 'example-game'\nbuttons = {}\n[pad]\npassthrough = true")
            .unwrap();
    let state = configured(vec![context], "example-game");
    let choice = crate::choice::Choice::new("Pick", vec![crate::choice::Entry::new("One")]);
    let state = world.run(state, Input::Choice(Box::new(choice)));
    assert_eq!(
        state.choice().map(crate::choice::Open::outcome),
        Some(crate::choice::Outcome::Cancelled),
        "a passthrough game keeps the pad"
    );
}

#[test]
fn the_right_stick_scrolls_an_open_choice_list_as_time_passes() {
    use crate::choice::{Choice, Entry};
    let mut world = World::default();
    let entries = (0..60).map(|index| Entry::new(format!("App {index}"))).collect();
    let state = world.run(
        State::default(),
        Input::Choice(Box::new(Choice::new("Open", entries).named())),
    );
    let state = world.run(
        state,
        Input::Sticks(Sticks {
            left: (0, 0),
            right: (0, 1000),
        }),
    );
    let state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_secs(1),
        },
    );
    let selected = state
        .choice()
        .and_then(crate::choice::Open::selected)
        .unwrap_or_default();
    assert!(selected > 10, "a second at full push moved {selected} rows");
}

fn record_fixture() -> State {
    let context = tehuti_protocol::parse_context(
        "app_id = 'record-fixture'\n[pad]\nrecord_action = { keys = 'ctrl+shift+d', force = true }\npush_to_talk = ['paddle_1']",
    ).unwrap();
    let mut state = configured(vec![context], "record-fixture");
    state
        .core_mut()
        .set_controller_push_to_talk(Some(ButtonName::Record));
    state
}

fn record_key_witness(world: &World) -> usize {
    world
        .trace
        .iter()
        .filter(|effect| {
            matches!(effect,
                Effect::Apply(Action::Key { key: KeyName::D, mods })
                    if mods.contains(&tehuti_protocol::Modifier::Ctrl)
                        && mods.contains(&tehuti_protocol::Modifier::Shift)
            )
        })
        .count()
}

fn record_speech_commands(world: &World) -> Vec<SpeechEffect> {
    world
        .trace
        .iter()
        .filter_map(|effect| {
            if let Effect::SpeechCommand(command) = effect {
                Some(command.clone())
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn record_opt_in_taps_once_without_speech_even_with_the_controller_bound_to_record() {
    let mut world = World::default();
    let mut state = world.run(record_fixture(), Input::Speech(SpeechInput::Available));
    world.trace.clear();
    for button in [ButtonState::Pressed, ButtonState::Pressed, ButtonState::Released] {
        state = world.run(state, pad_button(ButtonName::Record, button));
    }
    assert_eq!(record_key_witness(&world), 1);
    assert_eq!(record_speech_commands(&world), Vec::<SpeechEffect>::new());
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::PersistControllerTalk(..)))
    );
}

#[test]
fn record_alternative_starts_and_stops_speech() {
    let mut world = World::default();
    let mut state = world.run(record_fixture(), Input::Speech(SpeechInput::Available));
    world.trace.clear();
    for button in [ButtonState::Pressed, ButtonState::Released] {
        state = world.run(state, held_long_enough_to_talk(ButtonName::Paddle1, button));
    }
    assert_eq!(
        record_speech_commands(&world),
        [
            SpeechEffect::Start { session: 0 },
            SpeechEffect::Stop {
                session: 0,
                transcribe: true
            },
        ]
    );
    assert_eq!(record_key_witness(&world), 0);
}

#[test]
fn record_override_never_fires_in_a_password_field() {
    let mut world = World::default();
    let state = world.run(record_fixture(), Input::Speech(SpeechInput::Available));
    let state = world.run(
        state,
        Input::TextField {
            active: true,
            changed: true,
            kind: crate::keyboard::FieldKind::Password,
        },
    );
    world.trace.clear();
    let _state = tap_button(&mut world, state, ButtonName::Record);
    assert_eq!(record_key_witness(&world), 0);
    assert_eq!(record_speech_commands(&world), Vec::<SpeechEffect>::new());
}

#[test]
fn record_override_leaves_chord_owned_alternative_buttons_to_the_chord() {
    let context = tehuti_protocol::parse_context(
        "app_id = 'record-fixture'\n[pad]\nrecord_action = { keys = 'ctrl+shift+d', force = true }\npush_to_talk = ['select', 'dpad_up']",
    ).unwrap();
    let mut world = World::default();
    let state = configured(vec![context], "record-fixture");
    let state = world.run(state, Input::Speech(SpeechInput::Available));
    let state = world.run(state, pad_button(ButtonName::Select, ButtonState::Pressed));
    let state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
    world.trace.clear();
    let _state = tap_button(&mut world, state, ButtonName::DpadUp);
    assert_eq!(record_key_witness(&world), 0);
    assert_eq!(record_speech_commands(&world), Vec::<SpeechEffect>::new());
    assert!(world.trace.contains(&Effect::Apply(Action::Layout {
        action: tehuti_protocol::LayoutAction::FocusWorkspaceUp,
    })));
}

#[test]
fn record_alternative_keeps_password_field_speech_suppressed() {
    let mut world = World::default();
    let state = world.run(record_fixture(), Input::Speech(SpeechInput::Available));
    let state = world.run(
        state,
        Input::TextField {
            active: true,
            changed: true,
            kind: crate::keyboard::FieldKind::Password,
        },
    );
    world.trace.clear();
    let _state = tap_button(&mut world, state, ButtonName::Paddle1);
    assert_eq!(record_key_witness(&world), 0);
    assert_eq!(record_speech_commands(&world), Vec::<SpeechEffect>::new());
    assert_eq!(
        world
            .trace
            .iter()
            .filter(|effect| **effect == Effect::PasswordSpeechIgnored)
            .count(),
        2
    );
}

#[test]
fn record_press_ownership_survives_focus_changes_in_both_directions() {
    for from_override in [false, true] {
        let mut world = World::default();
        let mut state = world.run(record_fixture(), Input::Speech(SpeechInput::Available));
        if !from_override {
            state = world.event(state, focus("other-fixture"));
        }
        world.trace.clear();
        state = world.run(state, pad_button(ButtonName::Record, ButtonState::Pressed));
        state = world.event(
            state,
            focus(if from_override {
                "other-fixture"
            } else {
                "record-fixture"
            }),
        );
        state = world.run(state, pad_button(ButtonName::Record, ButtonState::Pressed));
        state = world.run(state, pad_button(ButtonName::Record, ButtonState::Released));
        assert_eq!(record_key_witness(&world), usize::from(from_override));
        let commands = record_speech_commands(&world);
        if from_override {
            assert_eq!(commands, Vec::<SpeechEffect>::new());
        } else {
            assert!(matches!(commands.first(), Some(SpeechEffect::Start { .. })));
            assert!(
                commands
                    .iter()
                    .any(|command| matches!(command, SpeechEffect::Stop { .. }))
            );
        }
        world.trace.clear();
        let _state = world.run(state, pad_button(ButtonName::Record, ButtonState::Pressed));
        assert_eq!(record_key_witness(&world), usize::from(!from_override));
    }
}

#[test]
fn record_override_does_not_replace_columns_or_passthrough_talk() {
    for passthrough in [false, true] {
        let mut world = World::default();
        let mut state = record_fixture();
        if passthrough {
            let source = "app_id = 'record-fixture'\n[pad]\npassthrough = true\nrecord_action = { keys = 'ctrl+shift+d', force = true }\npush_to_talk = ['paddle_1']";
            state = configured(
                vec![tehuti_protocol::parse_context(source).unwrap()],
                "record-fixture",
            );
            state
                .core_mut()
                .set_controller_push_to_talk(Some(ButtonName::Record));
        } else {
            state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Pressed));
            state = world.run(state, pad_button(ButtonName::Guide, ButtonState::Released));
        }
        state = world.run(state, Input::Speech(SpeechInput::Available));
        world.trace.clear();
        state = world.run(state, pad_button(ButtonName::Record, ButtonState::Pressed));
        let _state = world.run(state, pad_button(ButtonName::Record, ButtonState::Released));
        assert_eq!(record_key_witness(&world), 0);
        assert!(matches!(
            record_speech_commands(&world).first(),
            Some(SpeechEffect::Start { .. })
        ));
    }
}

#[test]
fn record_alternative_release_after_focus_change_cannot_leave_speech_running() {
    let mut world = World::default();
    let mut state = world.run(record_fixture(), Input::Speech(SpeechInput::Available));
    world.trace.clear();
    state = world.run(state, pad_button(ButtonName::Paddle1, ButtonState::Pressed));
    state = world.event(state, focus("other-fixture"));
    state = world.run(state, pad_button(ButtonName::Paddle1, ButtonState::Released));
    let commands = record_speech_commands(&world);
    assert!(matches!(commands.first(), Some(SpeechEffect::Start { .. })));
    assert_eq!(
        commands
            .iter()
            .filter(|command| matches!(command, SpeechEffect::Stop { .. }))
            .count(),
        1
    );
    world.trace.clear();
    let _state = world.run(state, pad_button(ButtonName::Record, ButtonState::Pressed));
    assert!(matches!(
        record_speech_commands(&world).first(),
        Some(SpeechEffect::Start { .. })
    ));
}

#[test]
fn record_override_leaves_the_open_keyboard_talk_binding_unchanged() {
    let mut world = World::default();
    let mut state = world.run(record_fixture(), Input::Speech(SpeechInput::Available));
    state = world.run(state, speech_event("keyboard"));
    assert!(state.keyboard().is_open());
    world.trace.clear();
    state = world.run(state, pad_button(ButtonName::Record, ButtonState::Pressed));
    let _state = world.run(state, pad_button(ButtonName::Record, ButtonState::Released));
    assert_eq!(record_key_witness(&world), 0);
    assert!(matches!(
        record_speech_commands(&world).first(),
        Some(SpeechEffect::Start { .. })
    ));
}

#[test]
fn record_alternative_select_and_supported_chord_talk_instead_of_default_actions() {
    for alternative in ["['select']", "['select', 'left_bumper']"] {
        let source = format!(
            "app_id = 'record-fixture'\n[pad]\nrecord_action = {{ keys = 'ctrl+shift+d', force = true }}\npush_to_talk = {alternative}"
        );
        let mut state = configured(
            vec![tehuti_protocol::parse_context(&source).unwrap()],
            "record-fixture",
        );
        state
            .core_mut()
            .set_controller_push_to_talk(Some(ButtonName::Record));
        let mut world = World::default();
        state = world.run(state, Input::Speech(SpeechInput::Available));
        world.trace.clear();
        state = world.run(
            state,
            held_long_enough_to_talk(ButtonName::Select, ButtonState::Pressed),
        );
        if alternative.contains("left_bumper") {
            assert_eq!(record_speech_commands(&world), Vec::<SpeechEffect>::new());
            state = world.run(
                state,
                held_long_enough_to_talk(ButtonName::LeftBumper, ButtonState::Pressed),
            );
        }
        state = world.run(
            state,
            held_long_enough_to_talk(ButtonName::Select, ButtonState::Released),
        );
        if alternative.contains("left_bumper") {
            state = world.run(
                state,
                held_long_enough_to_talk(ButtonName::LeftBumper, ButtonState::Released),
            );
        }
        assert_eq!(
            record_speech_commands(&world),
            [
                SpeechEffect::Start { session: 0 },
                SpeechEffect::Stop {
                    session: 0,
                    transcribe: true
                },
            ]
        );
        assert_eq!(record_key_witness(&world), 0);
        assert!(state.core().push_to_talk(ButtonName::Select));
        assert!(
            !world
                .trace
                .iter()
                .any(|effect| matches!(effect, Effect::MouseMode(true)))
        );
    }
}

#[test]
fn configure_aliases_resolve_to_canonical_routes() {
    use crate::unit_verbs::{SettingsRoute, settings_route};
    for phrase in [
        "configure microphone",
        "konfigurer mikrofon",
        " CONFIGURE  microphone! ",
    ] {
        assert_eq!(
            settings_route(phrase, Some("editor")),
            Some(SettingsRoute::Microphone)
        );
    }
    for phrase in [
        "configure",
        "configure this app",
        "configure context",
        "konfigurer",
        "konfigurer denne appen",
        "konfigurer kontekst",
    ] {
        assert_eq!(
            settings_route(phrase, Some("editor")),
            Some(SettingsRoute::CurrentContext {
                app_id: Some("editor".into()),
            }),
            "{phrase}"
        );
    }
    for phrase in [
        "configure microphones",
        "configure unknown",
        "configuration microphone",
        "reconfigure microphone",
        "please configure microphone",
        "configure mikrofon",
    ] {
        assert_eq!(settings_route(phrase, None), None, "{phrase}");
        assert_eq!(crate::unit_verbs::reserved_word(phrase), None, "{phrase}");
    }
}

#[test]
fn configure_microphone_opens_input_at_the_control_without_changing_the_device() {
    for phrase in ["configure microphone", "konfigurer mikrofon"] {
        let mut world = World::default();
        let chosen = MicrophoneChoice::Named("selected source".into());
        let state = world.run(
            State::default(),
            Input::InputChoices {
                speech_engine: SpeechEngine::Whisper,
                controller: ControllerChoice::Auto,
                microphone: chosen.clone(),
                disabled_controllers: Vec::new(),
                disabled_microphones: Vec::new(),
            },
        );
        world.trace.clear();
        let state = world.event(
            state,
            Event::Speech {
                text: Text::new(phrase.into()).unwrap(),
            },
        );
        assert!(state.settings().open);
        assert_eq!(state.settings().page, Page::Input);
        assert_eq!(state.settings().input.focus.row, MICROPHONE_ROW);
        assert_eq!(state.settings().input.microphone, chosen);
        assert!(
            !world
                .trace
                .iter()
                .any(|effect| matches!(effect, Effect::SettingsMicrophone(_)))
        );
    }
}

#[test]
fn configure_current_context_names_the_focused_window_even_without_a_context_mapping() {
    for phrase in [
        "configure",
        "configure this app",
        "configure context",
        "konfigurer",
        "konfigurer denne appen",
        "konfigurer kontekst",
    ] {
        for app_id in [Some("editor"), None] {
            let mut world = World::default();
            let state = world.event(State::default(), focus("previous"));
            let state = world.event(
                state,
                Event::Focus {
                    app_id: app_id.map(str::to_owned),
                    title: String::new(),
                },
            );
            world.trace.clear();
            let state = world.event(
                state,
                Event::Speech {
                    text: Text::new(phrase.into()).unwrap(),
                },
            );
            assert_eq!(
                world
                    .trace
                    .iter()
                    .filter(|effect| matches!(effect, Effect::ConfigureCurrentContext { .. }))
                    .collect::<Vec<_>>(),
                vec![&Effect::ConfigureCurrentContext {
                    app_id: app_id.map(str::to_owned)
                }],
                "{phrase}"
            );
            assert!(!state.settings().open);
        }
    }
}

#[test]
fn configure_stays_literal_during_dictation() {
    for phrase in [
        "configure microphone",
        "konfigurer mikrofon",
        "configure",
        "configure this app",
    ] {
        let mut world = World::default();
        let state = world.event(
            State::default(),
            Event::Speech {
                text: Text::new("keyboard".into()).unwrap(),
            },
        );
        world.trace.clear();
        let state = world.event(
            state,
            Event::Speech {
                text: Text::new(phrase.into()).unwrap(),
            },
        );
        assert_eq!(state.keyboard().draft(), phrase);
        assert!(!state.settings().open);
        assert!(
            !world
                .trace
                .iter()
                .any(|effect| matches!(effect, Effect::ConfigureCurrentContext { .. }))
        );
    }
}

#[test]
fn configure_owns_the_phrase_before_app_contexts_and_plugins() {
    for phrase in [
        "configure microphone",
        "configure this app",
        "konfigurer mikrofon",
        "konfigurer",
    ] {
        let context = tehuti_protocol::parse_context(&format!(
            "app_id = 'editor'\n[speech]\n'{phrase}' = {{ notify = 'shadow' }}"
        ))
        .unwrap();
        let mut world = World {
            plugin_active: true,
            ..World::default()
        };
        let state = world.event(
            State::new(crate::State::with_contexts(vec![context])),
            focus("editor"),
        );
        world.trace.clear();
        let state = world.event(
            state,
            Event::Speech {
                text: Text::new(phrase.into()).unwrap(),
            },
        );
        assert!(
            state.settings().open
                || world.trace.contains(&Effect::ConfigureCurrentContext {
                    app_id: Some("editor".into())
                })
        );
        assert!(!world.trace.iter().any(|effect| matches!(
            effect,
            Effect::DispatchPlugin {
                event: Event::Speech { .. },
                ..
            } | Effect::Apply(_)
        )));
        assert!(!crate::speech_falls_through(state.core(), phrase));
        assert!(crate::unit_verbs::reserved_word(phrase).is_some());
    }
}

fn ticker_context() -> State {
    configured(
        vec![tehuti_protocol::parse_context(
        "app_id = 'org.example.Editor'\n[ticker]\nenabled = true\n[buttons]\nsouth = { key = 'space' }",
    ).unwrap()],
        "org.example.Editor",
    )
}

fn ticker_entries(state: &State) -> Vec<crate::ticker::Entry> {
    state
        .core()
        .bar()
        .ticker()
        .expect("ticker shown")
        .entries
        .to_vec()
}

fn adjuster_hint(trigger: crate::ticker::Piece, label: &str) -> crate::ticker::Entry {
    crate::ticker::Entry {
        trigger: vec![trigger],
        result: vec![crate::ticker::Piece::Text(label.into())],
    }
}

#[test]
fn stack_ticker_leads_with_leave_and_merges_stick_entries() {
    use crate::ticker::Piece;
    let mut world = World::default();
    let state = ticker_context();
    let context = ticker_entries(&state);
    let pad = state.core().pad_family();
    let state = world.run(state, speech_event("stack"));
    let mut expected = vec![
        adjuster_hint(pad.piece(ButtonName::East), "Leave"),
        adjuster_hint(pad.piece(ButtonName::South), "Accept"),
    ];
    for (button, stick, label) in [
        (ButtonName::DpadLeft, "L←", "Merge or expel left"),
        (ButtonName::DpadRight, "L→", "Merge or expel right"),
        (ButtonName::DpadUp, "L↑", "Reorder up"),
        (ButtonName::DpadDown, "L↓", "Reorder down"),
    ] {
        expected.push(crate::ticker::Entry {
            trigger: vec![pad.piece(button), Piece::Chip(stick.into())],
            result: vec![Piece::Text(label.into())],
        });
    }
    expected.push(adjuster_hint(Piece::Chip("R←".into()), "Pull from right"));
    expected.push(adjuster_hint(Piece::Chip("R→".into()), "Pull from left"));
    assert_eq!(ticker_entries(&state), expected);
    let state = tap_button(&mut world, state, ButtonName::East);
    assert_eq!(ticker_entries(&state), context);
}

#[test]
fn ticker_restores_context_entries_after_adjuster_exit_during_focus_change() {
    let mut world = World::default();
    let state = ticker_context();
    let context = ticker_entries(&state);
    let state = world.run(state, speech_event("stack"));
    let state = tap_button(&mut world, state, ButtonName::DpadLeft);
    assert!(state.adjuster().is_some());
    let state = world.run(state, Input::FocusedWindowClosed);
    assert!(state.adjuster().is_none());
    assert_eq!(ticker_entries(&state), context);
}

#[test]
fn ticker_shows_value_controls_for_each_value_adjuster() {
    use crate::ticker::Piece;
    for (phrase, reply) in [
        ("width", Input::WindowSize(Some(500_000))),
        ("height", Input::WindowSize(Some(500_000))),
        ("volume", Input::Volume(Some(50))),
        ("brightness", Input::Brightness(Some(50))),
    ] {
        let mut world = World::default();
        let state = ticker_context();
        let context = ticker_entries(&state);
        let pad = state.core().pad_family();
        let state = world.run(state, speech_event(phrase));
        let state = world.run(state, reply);
        let mut expected = vec![
            adjuster_hint(pad.piece(pad.button(crate::pad::Role::Back)), "Revert and leave"),
            adjuster_hint(pad.piece(pad.button(crate::pad::Role::Confirm)), "Accept"),
        ];
        let (mut decrease, mut increase) = (Vec::new(), Vec::new());
        if phrase != "volume" {
            decrease.extend([pad.piece(ButtonName::DpadLeft), pad.piece(ButtonName::DpadDown)]);
            increase.extend([pad.piece(ButtonName::DpadRight), pad.piece(ButtonName::DpadUp)]);
        }
        if phrase != "width" && phrase != "height" {
            increase.push(Piece::Chip("L↑".into()));
            decrease.push(Piece::Chip("L↓".into()));
        }
        let decrease = crate::ticker::Entry {
            trigger: decrease,
            result: vec![Piece::Text("Decrease".into())],
        };
        let increase = crate::ticker::Entry {
            trigger: increase,
            result: vec![Piece::Text("Increase".into())],
        };
        if phrase == "volume" {
            expected.extend([increase, decrease]);
        } else {
            expected.extend([decrease, increase]);
        }
        assert_eq!(ticker_entries(&state), expected, "{phrase}");
        let state = tap_button(&mut world, state, pad.button(crate::pad::Role::Back));
        assert_eq!(ticker_entries(&state), context, "{phrase}");
    }
}

#[test]
fn title_pattern_context_applies_while_the_title_changes() {
    let contexts = [
        "app_id = 'console'\n[buttons]\n[speech]\nmark = { text = 'fallback' }",
        "app_id = 'console'\ntitle = '* - Nvim'\n[buttons]\n[speech]\nmark = { text = 'pattern' }",
    ]
    .map(|source| tehuti_protocol::parse_context(source).unwrap())
    .to_vec();
    let mut state = State::new(crate::State::with_contexts(contexts));
    let mut world = World::default();
    for title in ["a.md (~/docs) - Nvim", "b.md (~/docs) - Nvim"] {
        state = world.event(
            state,
            Event::Focus {
                app_id: Some("console".into()),
                title: title.into(),
            },
        );
        world.trace.clear();
        state = world.run(state, speech_event("mark"));
        assert!(world.trace.contains(&Effect::Apply(Action::Text {
            text: Text::new("pattern".into()).unwrap()
        })));
    }
}

#[test]
fn exact_title_context_wins_over_a_pattern() {
    for titles in [
        ["* - Nvim", "a.md (~/docs) - Nvim"],
        ["a.md (~/docs) - Nvim", "* - Nvim"],
    ] {
        let contexts = titles
            .map(|title| {
                tehuti_protocol::parse_context(&format!(
            "app_id = 'console'\ntitle = '{title}'\n[buttons]\n[speech]\nmark = {{ text = '{title}' }}"
        )).unwrap()
            })
            .to_vec();
        let mut world = World::default();
        let state = world.event(
            State::new(crate::State::with_contexts(contexts)),
            Event::Focus {
                app_id: Some("console".into()),
                title: "a.md (~/docs) - Nvim".into(),
            },
        );
        world.trace.clear();
        let _state = world.run(state, speech_event("mark"));
        assert!(world.trace.contains(&Effect::Apply(Action::Text {
            text: Text::new("a.md (~/docs) - Nvim".into()).unwrap()
        })));
    }
}

#[test]
fn first_loaded_matching_title_pattern_wins() {
    for titles in [["*Editor*", "notes*"], ["notes*", "*Editor*"]] {
        let contexts = titles
            .map(|title| {
                tehuti_protocol::parse_context(&format!(
                "app_id = 'console'\ntitle = '{title}'\n[buttons]\n[speech]\nmark = {{ text = '{title}' }}"
            )).unwrap()
            })
            .to_vec();
        let mut world = World::default();
        let state = world.event(
            State::new(crate::State::with_contexts(contexts)),
            Event::Focus {
                app_id: Some("console".into()),
                title: "notes - Editor".into(),
            },
        );
        world.trace.clear();
        let _state = world.run(state, speech_event("mark"));
        assert!(world.trace.contains(&Effect::Apply(Action::Text {
            text: Text::new(titles.into_iter().next().unwrap().into()).unwrap(),
        })));
    }
}

fn talk_after(world: &mut World, state: State, name: ButtonName, button: ButtonState, wait_ms: u64) -> State {
    world.run(
        state,
        Input::Event {
            event: Event::Button { name, state: button },
            elapsed: Duration::from_millis(wait_ms),
        },
    )
}

fn ready_to_talk(world: &mut World, name: &str) -> State {
    let state = configured(
        vec![
            tehuti_protocol::parse_context(&format!(
                "app_id = 'editor'\n[pad]\nrecord_action = {{ keys = 'ctrl+shift+d', force = true }}\npush_to_talk = ['{name}']"
            ))
            .unwrap(),
        ],
        "editor",
    );
    world.run(state, Input::Speech(SpeechInput::Available))
}

fn bar_says(state: &State, text: &str) -> bool {
    state
        .core()
        .bar()
        .segments()
        .iter()
        .any(|segment| segment.text == text)
}

fn transcribes(world: &World) -> bool {
    world.trace.iter().any(|effect| {
        matches!(
            effect,
            Effect::SpeechCommand(SpeechEffect::Stop { transcribe: true, .. })
        )
    })
}

fn told_to_hold(world: &World) -> usize {
    world
        .trace
        .iter()
        .filter(|effect| matches!(effect, Effect::SpeechFailed { .. }))
        .count()
}

#[test]
fn a_tapped_talk_button_shows_how_to_talk() {
    for held_ms in [0, 80, 299] {
        let mut world = World::default();
        let state = ready_to_talk(&mut world, "paddle_1");
        let state = talk_after(&mut world, state, ButtonName::Paddle1, ButtonState::Pressed, 900);
        let state = talk_after(
            &mut world,
            state,
            ButtonName::Paddle1,
            ButtonState::Released,
            held_ms,
        );
        assert!(bar_says(&state, "Hold to talk"), "{held_ms} ms");
        assert_eq!(told_to_hold(&world), 1, "{held_ms} ms");
        assert!(!transcribes(&world), "{held_ms} ms");
        let _state = world.run(
            state,
            Input::Speech(SpeechInput::Transcript {
                session: 0,
                text: Text::new("close".into()).unwrap(),
            }),
        );
        assert!(
            !world
                .trace
                .iter()
                .any(|effect| matches!(effect, Effect::Handle(Event::Speech { .. }) | Effect::Apply(_)))
        );
    }
}

#[test]
fn a_short_word_is_still_heard() {
    for held_ms in [300, 500] {
        let mut world = World::default();
        let state = ready_to_talk(&mut world, "paddle_1");
        let state = talk_after(&mut world, state, ButtonName::Paddle1, ButtonState::Pressed, 0);
        let state = talk_after(
            &mut world,
            state,
            ButtonName::Paddle1,
            ButtonState::Released,
            held_ms,
        );
        assert!(transcribes(&world), "{held_ms} ms");
        let text = Text::new("close".into()).unwrap();
        let _state = world.run(
            state,
            Input::Speech(SpeechInput::Transcript {
                session: 0,
                text: text.clone(),
            }),
        );
        assert!(
            world.trace.contains(&Effect::Handle(Event::Speech { text })),
            "{held_ms} ms"
        );
        assert_eq!(told_to_hold(&world), 0, "{held_ms} ms");
    }
}

#[test]
fn a_double_tap_on_the_talk_button_keeps_its_own_meaning() {
    let mut world = World::default();
    let mut state = ready_to_talk(&mut world, "select");
    for active in [true, false] {
        world.trace.clear();
        for wait_ms in [900, 100] {
            state = talk_after(
                &mut world,
                state,
                ButtonName::Select,
                ButtonState::Pressed,
                wait_ms,
            );
            state = talk_after(&mut world, state, ButtonName::Select, ButtonState::Released, 100);
        }
        state = world.run(
            state,
            Input::Tick {
                elapsed: Duration::from_secs(1),
            },
        );
        assert!(world.trace.contains(&Effect::MouseMode(active)));
        assert_eq!(told_to_hold(&world), 0);
        assert!(!transcribes(&world));
    }
}

#[test]
fn a_single_tap_on_view_as_the_talk_button_shows_how_to_talk_after_the_double_tap_window() {
    let mut world = World::default();
    let state = ready_to_talk(&mut world, "select");
    let state = talk_after(&mut world, state, ButtonName::Select, ButtonState::Pressed, 0);
    let state = talk_after(&mut world, state, ButtonName::Select, ButtonState::Released, 100);
    assert_eq!(told_to_hold(&world), 0);
    let state = world.run(
        state,
        Input::Tick {
            elapsed: Duration::from_millis(301),
        },
    );
    assert_eq!(told_to_hold(&world), 1);
    assert!(bar_says(&state, "Hold to talk"));
    let state = talk_after(&mut world, state, ButtonName::Select, ButtonState::Pressed, 100);
    let _state = talk_after(&mut world, state, ButtonName::Select, ButtonState::Released, 600);
    assert!(transcribes(&world), "the next hold talks");
    assert!(!world.trace.contains(&Effect::MouseMode(true)));
}

fn settled(trace: &[Effect]) -> Vec<(Option<u64>, preview::SpeechOutcome)> {
    trace
        .iter()
        .filter_map(|effect| {
            if let Effect::SpeechRouted { number, outcome, .. } = effect {
                Some((*number, outcome.clone()))
            } else {
                None
            }
        })
        .collect()
}

fn plugin_phrase_world(plugin: usize, request_id: u64) -> (World, State, RequestKey) {
    let context =
        tehuti_protocol::parse_context("app_id = 'plug'\n[buttons]\n[speech]\nhello = { text = 'fallback' }")
            .unwrap();
    let key = RequestKey { plugin, request_id };
    let world = World {
        plugin_active: true,
        request: Some((key, vec![Permission::Text])),
        ..World::default()
    };
    (world, configured(vec![context], "plug"), key)
}

fn text_action(text: &str) -> Action {
    Action::Text {
        text: Text::new(text.into()).unwrap(),
    }
}

proptest! {
    #[test]
    fn a_plugin_phrase_settles_once_however_the_request_ends(plugin in 0_usize..8, ending in 0_u8..3) {
        let (mut world, state, key) = plugin_phrase_world(plugin, 1);
        let state = world.run(state, speech_event("hello"));
        prop_assert!(settled(&world.trace).is_empty(), "a waiting request has not settled");
        world.trace.clear();
        let state = match ending {
            0 => world.run(state, Input::PluginReply { key, result: Ok(vec![text_action("plugin")]) }),
            1 => world.run(state, Input::PluginReply { key, result: Ok(vec![]) }),
            _ => world.run(state, Input::Tick { elapsed: crate::plugin::SPEECH_BUDGET }),
        };
        prop_assert_eq!(state.core().pending_decisions(), 0);
        let expected = (ending == 0).then_some(plugin);
        let settled = settled(&world.trace);
        prop_assert_eq!(settled.len(), 1, "exactly one outcome");
        prop_assert_eq!(plugin_of(&settled[0].1), expected);
        prop_assert!(expected.is_some() || matches!(settled[0].1, preview::SpeechOutcome::Ran(_)));
        prop_assert_eq!(
            world.trace.contains(&Effect::PluginAction(text_action("fallback"))),
            ending == 1,
            "the effects show the fallback exactly when the outcome is not the plugin's"
        );
    }

    #[test]
    fn a_newer_take_leaves_the_waiting_request_to_settle_in_its_own_order(first_answers in prop::bool::ANY) {
        let (mut world, state, first) = plugin_phrase_world(1, 1);
        let state = world.run(state, speech_event("hello"));
        let second = RequestKey { plugin: 2, request_id: 2 };
        world.request = Some((second, vec![Permission::Text]));
        let state = world.run(state, speech_event("hello"));
        prop_assert!(settled(&world.trace).is_empty());
        prop_assert_eq!(state.core().pending_decisions(), 2);
        let (state, order) = if first_answers {
            let state = world.run(state, Input::PluginReply { key: first, result: Ok(vec![text_action("one")]) });
            (world.run(state, Input::PluginReply { key: second, result: Ok(vec![]) }), [1, 2])
        } else {
            let state = world.run(state, Input::PluginReply { key: second, result: Ok(vec![text_action("two")]) });
            (world.run(state, Input::Tick { elapsed: crate::plugin::SPEECH_BUDGET }), [2, 1])
        };
        prop_assert_eq!(state.core().pending_decisions(), 0);
        let settled = settled(&world.trace);
        prop_assert_eq!(settled.len(), 2, "one outcome per admitted transcript");
        prop_assert_eq!(settled.iter().map(|(number, _)| *number).collect::<Vec<_>>(), vec![None, None], "injected phrases carry no number");
        let plugins: Vec<_> = settled.iter().map(|(_, outcome)| plugin_of(outcome)).collect();
        let expected = order.map(|plugin| (first_answers == (plugin == 1)).then_some(plugin));
        prop_assert_eq!(plugins, expected.to_vec());
        for (_, outcome) in &settled {
            prop_assert!(plugin_of(outcome).is_some() || matches!(outcome, preview::SpeechOutcome::Ran(_)), "a take no plugin answered settles as the fallback command: {:?}", outcome);
        }
    }
}

#[test]
fn a_context_reload_settles_waiting_transcripts_as_nothing() {
    let (mut world, mut state, _) = plugin_phrase_world(0, 1);
    state = world.run(state, speech_event("hello"));
    assert_eq!(state.core().pending_decisions(), 1);
    let dropped = state.replace_core(crate::State::default());
    assert_eq!(dropped.len(), 1);
    assert!(matches!(
        &dropped[0],
        Effect::SpeechRouted {
            outcome: preview::SpeechOutcome::Unmatched { typed: false },
            ..
        }
    ));
    assert_eq!(state.core().pending_decisions(), 0);
}

#[derive(Debug, PartialEq, Eq)]
enum Expected {
    Ran,
    Typed,
    Unmatched,
    NoEffect,
    Ignored,
}

fn plugin_of(outcome: &preview::SpeechOutcome) -> Option<usize> {
    if let preview::SpeechOutcome::Plugin { plugin } = outcome {
        Some(*plugin)
    } else {
        None
    }
}

fn without_routing(trace: &[Effect]) -> Vec<Effect> {
    trace
        .iter()
        .filter(|effect| !matches!(effect, Effect::SpeechRouted { .. }))
        .cloned()
        .collect()
}

fn kind(outcome: &preview::SpeechOutcome) -> Expected {
    match outcome {
        preview::SpeechOutcome::Ran(_) => Expected::Ran,
        preview::SpeechOutcome::Typed => Expected::Typed,
        preview::SpeechOutcome::Unmatched { .. } => Expected::Unmatched,
        preview::SpeechOutcome::Ignored => Expected::Ignored,
        preview::SpeechOutcome::NoEffect => Expected::NoEffect,
        preview::SpeechOutcome::Plugin { .. } => panic!("no plugin in this table"),
    }
}

type Case = (
    &'static str,
    bool,
    &'static str,
    Expected,
    Option<Action>,
    Option<&'static str>,
);

const MAPPED: &str = "app_id = 'app'\n[buttons]\n[speech]\nhello = { text = 'hi' }";
const TYPING: &str =
    "app_id = 'app'\nunmatched_speech = 'type'\n[buttons]\n[speech]\nhello = { text = 'hi' }";
const FUZZY: &str = "app_id = 'app'\n[buttons]\n[speech]\n'Start Garden.' = { launch = 'garden.desktop' }\n[speech_matching]\nfuzzy = true";

fn hand_written_cases() -> Vec<Case> {
    let launch = Action::Launch {
        desktop_entry: Text::new("garden.desktop".into()).unwrap(),
    };
    vec![
        (MAPPED, false, "pop the hood", Expected::Ran, None, None),
        (
            MAPPED,
            false,
            "hello",
            Expected::Ran,
            Some(text_action("hi")),
            Some("hello"),
        ),
        (MAPPED, false, "zebra quartz", Expected::Unmatched, None, None),
        (MAPPED, true, "zebra quartz", Expected::Typed, None, None),
        (
            TYPING,
            false,
            "zebra quartz",
            Expected::Unmatched,
            Some(text_action("zebra quartz ")),
            None,
        ),
        (
            TYPING,
            false,
            "hello",
            Expected::Ran,
            Some(text_action("hi")),
            Some("hello"),
        ),
        (MAPPED, false, "keyboard", Expected::Ran, None, None),
        (MAPPED, false, "tab left", Expected::NoEffect, None, None),
        (MAPPED, false, "save this as notes", Expected::Ran, None, None),
        (
            FUZZY,
            false,
            "start garden",
            Expected::Ran,
            Some(launch),
            Some("start garden"),
        ),
    ]
}

#[test]
fn what_a_phrase_does_by_hand_written_table() {
    for (source, keyboard, phrase, expected, resolved, verb) in hand_written_cases() {
        let mut world = World::default();
        let mut state = configured(vec![tehuti_protocol::parse_context(source).unwrap()], "app");
        if keyboard {
            state = with_open_keyboard(&mut world, state);
        }
        world.trace.clear();
        let _state = world.run(state, speech_event(phrase));
        let routed: Vec<_> = world
            .trace
            .iter()
            .filter_map(|effect| {
                if let Effect::SpeechRouted {
                    outcome,
                    said: Said::Words { matched, first, .. },
                    ..
                } = effect
                {
                    Some((kind(outcome), first.clone(), matched.clone()))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(routed.len(), 1, "{phrase}");
        assert_eq!(routed[0].0, expected, "{phrase}");
        if resolved.is_some() {
            assert_eq!(routed[0].1, resolved, "{phrase} resolved action");
        }
        assert_eq!(routed[0].2.as_deref(), verb, "{phrase} verb");
    }
}

#[test]
fn a_plugin_answer_after_a_password_field_took_focus_carries_no_words() {
    for answer in [Ok(vec![text_action("plugin")]), Ok(vec![])] {
        let (mut world, state, key) = plugin_phrase_world(3, 1);
        let state = world.run(state, speech_event("hello"));
        let state = world.run(
            state,
            Input::TextField {
                active: true,
                changed: true,
                kind: crate::keyboard::FieldKind::Password,
            },
        );
        world.trace.clear();
        let _state = world.run(state, Input::PluginReply { key, result: answer });
        let said: Vec<_> = world
            .trace
            .iter()
            .filter_map(|effect| {
                if let Effect::SpeechRouted { said, .. } = effect {
                    Some(said.clone())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(said, vec![Said::Secret]);
    }
}

#[test]
fn a_phrase_taken_and_left_without_effect_does_not_fall_through_to_a_model() {
    let mut world = World::default();
    let state = configured(vec![tehuti_protocol::parse_context(MAPPED).unwrap()], "app");
    for phrase in ["tab left", "tab right"] {
        assert!(!state.speech_falls_through(phrase), "{phrase}");
        assert_eq!(state.unmatched_speech_commands(phrase), None, "{phrase}");
        world.trace.clear();
        let _state = world.run(state.clone(), speech_event(phrase));
        let outcomes: Vec<_> = settled(&world.trace)
            .into_iter()
            .map(|(_, outcome)| outcome)
            .collect();
        assert_eq!(outcomes, vec![preview::SpeechOutcome::NoEffect], "{phrase}");
    }
    assert!(state.speech_falls_through("zebra quartz umbrella"));
}

#[test]
fn an_injected_phrase_settles_without_a_number() {
    let mut world = World::default();
    let state = configured(vec![tehuti_protocol::parse_context(MAPPED).unwrap()], "app");
    let _state = world.run(state, speech_event("hello"));
    let numbers: Vec<_> = settled(&world.trace)
        .into_iter()
        .map(|(number, _)| number)
        .collect();
    assert_eq!(numbers, vec![None]);
}

#[test]
fn saying_save_this_as_asks_the_compositor_to_save_the_destination() {
    let mut world = World::default();
    let state = configured(vec![tehuti_protocol::parse_context(MAPPED).unwrap()], "app");
    let _state = world.run(state, speech_event("Save this as notes."));
    assert!(
        world
            .trace
            .contains(&Effect::SaveDestination { name: "notes".into() })
    );
    let outcomes: Vec<_> = settled(&world.trace)
        .into_iter()
        .map(|(_, outcome)| outcome)
        .collect();
    assert!(
        matches!(outcomes.as_slice(), [preview::SpeechOutcome::Ran(_)]),
        "{outcomes:?}"
    );
}

#[test]
fn saving_a_destination_is_not_offered_while_dictating() {
    let mut world = World::default();
    let state = configured(vec![tehuti_protocol::parse_context(MAPPED).unwrap()], "app");
    let state = with_open_keyboard(&mut world, state);
    world.trace.clear();
    let _state = world.run(state, speech_event("save this as notes"));
    assert!(
        !world
            .trace
            .iter()
            .any(|effect| matches!(effect, Effect::SaveDestination { .. }))
    );
}
