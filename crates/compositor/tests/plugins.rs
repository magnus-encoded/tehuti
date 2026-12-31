//! Plugin isolation laws through public seams and real child processes.

#![cfg(test)]

mod recording_client;

pub mod plugins {
    use core::cell::{Cell, RefCell};
    use core::time::Duration;
    use proptest::prelude::*;
    use smithay::reexports::{calloop::EventLoop, wayland_server::Display};
    use std::rc::Rc;
    use std::{
        io::Write,
        os::unix::fs::PermissionsExt,
        sync::{Arc, Mutex, Once},
        time::Instant,
    };
    use tehuti::{plugins::install_with_clock, state::Compositor};
    use tehuti_protocol::{
        ButtonName, ButtonState, Event, KeyName, Manifest, Permission, StartPolicy, Subscription,
    };

    pub(super) struct Harness {
        event_loop: EventLoop<'static, Compositor>,
        pub(super) compositor: Compositor,
        pub(super) directory: tempfile::TempDir,
        now: Rc<Cell<Instant>>,
        pub(super) display: Display<Compositor>,
    }

    impl Harness {
        fn new(manifest: &Manifest, mode: &str, version: u64, encoding: &str) -> Self {
            Self::with_script(manifest, &plugin_script(mode, version, encoding))
        }

        pub(super) fn with_script(manifest: &Manifest, script: &str) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let executable = directory.path().join("plugin.py");
            std::fs::write(&executable, script).unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(
                directory.path().join("plugin.json"),
                serde_json::to_vec(manifest).unwrap(),
            )
            .unwrap();
            Self::from_directory(directory)
        }

        pub(super) fn from_directory(directory: tempfile::TempDir) -> Self {
            let display = Display::new().unwrap();
            let mut compositor = Compositor::new(&display.handle()).unwrap();
            let event_loop = EventLoop::try_new().unwrap();
            let now = Rc::new(Cell::new(Instant::now()));
            let time = now.clone();
            let clock: Rc<dyn Fn() -> Instant> = Rc::new(move || time.get());
            compositor.set_clock(clock.clone());
            compositor.set_plugins(
                install_with_clock(&event_loop, directory.path(), |state| state, clock).unwrap(),
            );
            rustix::fs::mknodat(
                rustix::fs::CWD,
                directory.path().join("gate"),
                rustix::fs::FileType::Fifo,
                rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
                0,
            )
            .unwrap();
            Self {
                event_loop,
                compositor,
                directory,
                now,
                display,
            }
        }

        pub(super) fn pump_until(&mut self, condition: impl Fn(&Self) -> bool) {
            self.pump(Duration::from_millis(1), condition);
        }

        pub(super) fn pump(&mut self, step: Duration, condition: impl Fn(&Self) -> bool) {
            let started = Instant::now();
            while !condition(self) {
                assert!(
                    started.elapsed() < Duration::from_secs(5),
                    "plugin did not progress"
                );
                self.now.set(self.now.get().checked_add(step).unwrap());
                self.compositor.advance_time();
                self.event_loop
                    .dispatch(Duration::from_millis(5), &mut self.compositor)
                    .unwrap();
            }
        }

        pub(super) fn tick_without_events(&mut self, elapsed: Duration) {
            self.now.set(self.now.get().checked_add(elapsed).unwrap());
            self.compositor.advance_time();
        }

        pub(super) fn dispatch_once(&mut self) {
            self.event_loop
                .dispatch(Duration::from_millis(5), &mut self.compositor)
                .unwrap();
        }

        fn ready(&mut self) {
            self.compositor
                .controller_input(tehuti_core::controller::Input::Event(Event::Focus {
                    app_id: Some("test".into()),
                    title: String::new(),
                }));
            self.pump_until(|harness| {
                harness.compositor.initialized_plugins() == 1
                    && harness.directory.path().join("replied").exists()
            });
        }

        pub(super) fn send(&mut self, events: impl IntoIterator<Item = Event>) {
            for event in events {
                self.compositor
                    .controller_input(tehuti_core::controller::Input::Event(event));
                if self.compositor.quit_requested() {
                    break;
                }
            }
        }

        fn release_reply_after(&mut self, elapsed: Duration) {
            self.pump_until(|harness| harness.directory.path().join("waiting").exists());
            self.now.set(self.now.get().checked_add(elapsed).unwrap());
            std::fs::write(self.directory.path().join("gate"), b"x").unwrap();
            let started = Instant::now();
            while !self.directory.path().join("replied").exists() {
                assert!(started.elapsed() < Duration::from_secs(5), "plugin reply blocked");
                std::thread::yield_now();
            }
        }

        fn received(&self) -> Vec<serde_json::Value> {
            std::fs::read_to_string(self.directory.path().join("received"))
                .unwrap_or_default()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }
    }

    #[test]
    fn plugins_receive_only_balanced_buttons_from_the_connected_session() {
        use tehuti_core::controller::Input;
        let mut harness = Harness::new(&manifest(), "empty", 0, "json");
        harness.ready();
        let press = button(ButtonName::East);
        let release = Event::Button {
            name: ButtonName::East,
            state: ButtonState::Released,
        };
        harness.send([release.clone(), press.clone(), press.clone()]);
        harness.compositor.controller_input(Input::Disconnected);
        harness.send([press.clone(), release.clone()]);
        harness.compositor.controller_input(Input::Reconnected);
        harness.send([release.clone(), press, release.clone(), release, focus("test")]);
        harness.pump_until(|harness| {
            harness
                .received()
                .iter()
                .filter(|message| message["method"] == "focus")
                .count()
                == 2
        });
        let buttons: Vec<_> = harness
            .received()
            .into_iter()
            .filter(|message| message["method"] == "button")
            .map(|message| {
                (
                    message["params"]["name"].clone(),
                    message["params"]["state"].clone(),
                )
            })
            .collect();
        assert_eq!(
            buttons,
            vec![
                (serde_json::json!("east"), serde_json::json!("pressed")),
                (serde_json::json!("east"), serde_json::json!("released")),
                (serde_json::json!("east"), serde_json::json!("pressed")),
                (serde_json::json!("east"), serde_json::json!("released")),
            ]
        );
    }

    fn plugin_script(mode: &str, version: u64, encoding: &str) -> String {
        format!(
            r"#!/usr/bin/env python3
import json, sys
held = None
from pathlib import Path
root = Path(__file__).parent
(root / 'pid').write_text(str(__import__('os').getpid()))
for line in sys.stdin:
    message = json.loads(line)
    with (root / 'received').open('a') as log:
        log.write(line)
    if 'method' not in message:
        continue
    if message['method'] == 'initialize':
        if {mode:?} == 'slow_initialize':
            (root / 'waiting').write_text('yes')
            with (root / 'gate').open('rb', buffering=0) as gate:
                gate.read(1)
        result = {{'protocol_version': {version}, 'encoding': {encoding:?}, 'events': ['button', 'focus']}}
    elif message['method'] == 'button':
        if {mode:?} == 'out_of_order':
            if held is None:
                held = message['id']
                continue
            print(json.dumps({{'jsonrpc': '2.0', 'id': message['id'], 'result': []}}), flush=True)
            print(json.dumps({{'jsonrpc': '2.0', 'id': held, 'result': [{{'type': 'quit'}}]}}), flush=True)
            (root / 'replied').write_text('yes')
            continue
        if {mode:?} == 'slow':
            (root / 'waiting').write_text('yes')
            with (root / 'gate').open('rb', buffering=0) as gate:
                gate.read(1)
        result = [{{'type': 'quit'}}] if {mode:?} not in ('empty', 'duplicate') else []
    else:
        continue
    if message['method'] == 'button' and {mode:?} == 'invalid_action':
        print(json.dumps({{'jsonrpc':'2.0','id':42,'method':'submit_actions','params':{{'event_id':message['id'],'actions':[{{'type':'key','key':'UnknownKey'}}]}}}}), flush=True)
        continue
    if message['method'] == 'button' and {mode:?} == 'junk':
        sys.stdout.write('not json\n' + 'x' * 70000 + '\n')
    if message['method'] == 'button' and {mode:?} == 'notice':
        print(json.dumps({{'jsonrpc': '2.0', 'method': 'actions', 'params': {{'actions': [{{'type': 'quit'}}]}}}}), flush=True)
        result = []
    if message['method'] == 'button' and {mode:?} == 'error':
        error = json.loads((root / 'error').read_text())
        print(json.dumps({{'jsonrpc': '2.0', 'id': message['id'], 'error': error}}), flush=True)
        print(json.dumps({{'jsonrpc': '2.0', 'id': message['id'], 'result': [{{'type': 'quit'}}]}}), flush=True)
    else:
        print(json.dumps({{'jsonrpc': '2.0', 'id': message['id'], 'result': result}}), flush=True)
    if message['method'] == 'button' and {mode:?} == 'duplicate':
        print(json.dumps({{'jsonrpc': '2.0', 'id': message['id'], 'result': [{{'type': 'quit'}}]}}), flush=True)
    (root / 'replied').write_text('yes')
"
        )
    }

    #[test]
    fn the_first_transcript_that_names_a_registered_adjuster_is_logged_as_matched() {
        use tehuti::modality_log::{FileSink, Line, Record, Recorder, SpeechOutcome, Stamp};
        use tehuti_core::speech::SpeechInput;

        let mut manifest = manifest();
        manifest.adjusters = vec![
            serde_json::from_value(serde_json::json!({
                "name": "contrast", "minimum": 0, "maximum": 200, "value": 80
            }))
            .unwrap(),
        ];
        let mut harness = Harness::new(&manifest, "empty", 0, "json");
        harness.ready();
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("modality.jsonl");
        harness.compositor.set_modality_log(Recorder::start(
            FileSink::open(path.clone(), FileSink::DEFAULT_CAP_BYTES).unwrap(),
            Stamp {
                elapsed: harness.compositor.start_time.elapsed(),
                unix_ms: 1,
            },
        ));
        harness.compositor.speech_input(SpeechInput::Available);
        harness.compositor.speech_input(SpeechInput::Press);
        harness.compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(300),
        });
        harness.compositor.speech_input(SpeechInput::Release);
        harness.compositor.speech_input(SpeechInput::Transcript {
            session: 0,
            text: tehuti_protocol::Text::new("contrast".into()).unwrap(),
        });
        drop(harness.compositor.end_modality_log());
        let outcomes: Vec<SpeechOutcome> = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Line>(line).unwrap().record)
            .filter_map(|record| match record {
                Record::Speech { outcome, .. } => Some(outcome),
                Record::SessionStart
                | Record::SessionEnd
                | Record::Input { .. }
                | Record::Fallback { .. }
                | Record::GuideChord { .. }
                | Record::LevelChanged { .. }
                | Record::SurfaceOpened { .. } => None,
            })
            .collect();
        assert_eq!(outcomes, vec![SpeechOutcome::Matched]);
    }

    #[test]
    fn registered_adjusters_deliver_previews_and_reverts_without_button_requests() {
        let mut manifest = manifest();
        manifest.adjusters = vec![
            serde_json::from_value(serde_json::json!({
                "name": "contrast", "minimum": 0, "maximum": 200, "value": 80
            }))
            .unwrap(),
        ];
        let mut harness = Harness::new(&manifest, "empty", 0, "json");
        harness.ready();
        harness.send([Event::Speech {
            text: tehuti_protocol::Text::new("contrast".into()).unwrap(),
        }]);
        assert_eq!(harness.compositor.adjuster().unwrap().value(), 80);
        harness.compositor.sample_sticks(tehuti_core::dispatch::Sticks {
            left: (0, -1000),
            right: (0, 0),
        });
        harness.send([Event::Tick {
            elapsed: Duration::from_millis(100),
        }]);
        assert_eq!(harness.compositor.adjuster().unwrap().value(), 90);
        harness.send([Event::Button {
            name: ButtonName::East,
            state: ButtonState::Pressed,
        }]);
        harness.pump_until(|harness| {
            harness
                .received()
                .iter()
                .any(|message| message["method"] == "adjuster" && message["params"]["finished"] == true)
        });
        let received = harness.received();
        assert!(received.iter().any(|message| message["method"] == "adjuster"
            && message["params"]["value"] == 90
            && message["params"]["finished"] == false));
        assert!(received.iter().any(|message| message["method"] == "adjuster"
            && message["params"]["value"] == 80
            && message["params"]["finished"] == true));
        assert!(!received.iter().any(|message| message["method"] == "button"));
    }

    pub(super) fn manifest() -> Manifest {
        Manifest {
            adjusters: Vec::new(),
            plugin_id: None,
            author: None,
            security_contact: None,
            kind: tehuti_protocol::PluginKind::Application,
            verbs: Vec::new(),
            executable: "plugin.py".into(),
            app_ids: vec!["test".into()],
            events: vec![Subscription::Button, Subscription::Focus],
            start: StartPolicy::Always,
            permissions: vec![Permission::Quit],
        }
    }

    pub(super) fn focus(app_id: &str) -> Event {
        Event::Focus {
            app_id: Some(app_id.into()),
            title: String::new(),
        }
    }

    fn context(
        app_id: &str,
        mappings: &std::collections::HashMap<ButtonName, KeyName>,
    ) -> tehuti_protocol::Context {
        let mut source = format!("app_id = '{app_id}'\n[buttons]\n");
        for (name, key) in mappings {
            if *name == ButtonName::Record {
                continue;
            }
            let name = serde_json::to_value(name).unwrap();
            let key = serde_json::to_value(key).unwrap();
            source =
                source + "[buttons." + name.as_str().unwrap() + "]\nkey = '" + key.as_str().unwrap() + "'\n";
        }
        tehuti_protocol::parse_context(&source).unwrap()
    }

    fn button(name: ButtonName) -> Event {
        Event::Button {
            name,
            state: ButtonState::Pressed,
        }
    }

    /// The reply a dispatch effect asks for, recording routed plugin events.
    #[expect(
        clippy::too_many_lines,
        reason = "one match names every effect that needs no reply"
    )]
    fn answer(
        effect: tehuti_core::dispatch::Effect,
        routed: &mut Vec<Event>,
    ) -> Option<tehuti_core::dispatch::Input> {
        use tehuti_core::dispatch::{Effect, Input};
        match effect {
            Effect::QueryPlugin(_) => return Some(Input::PluginActive(true)),
            Effect::DispatchPlugin {
                event: dispatched,
                route,
            } => {
                if route {
                    routed.push(dispatched);
                }
                return Some(Input::PluginRequest(None));
            }
            Effect::ReadClock => return Some(Input::ClockRead(Duration::ZERO)),
            Effect::Supervise => return Some(Input::Supervised(vec![])),
            Effect::ConfirmSecret(_) => return Some(Input::SecretConfirmation(false)),
            Effect::SpeechCommand(_) => return Some(Input::SpeechSent(true)),
            Effect::PollSpeech(_) => return Some(Input::SpeechPolled(vec![])),
            Effect::InvalidReply => panic!("valid dispatch replies"),
            Effect::ChooseLauncher(_)
            | Effect::LauncherUsed(_)
            | Effect::OpenLauncher(_)
            | Effect::ConfigureCurrentContext { .. }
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
            | Effect::AdjusterValue { .. }
            | Effect::ShowInfo(_)
            | Effect::Playback(_)
            | Effect::DismissInfo
            | Effect::RunMenuCommand(_)
            | Effect::SettingsMode(_)
            | Effect::PersistMode(_)
            | Effect::SettingsBarFont(_)
            | Effect::SettingsBarCorner(_)
            | Effect::SetUpdateChannel(_)
            | Effect::SettingsModalityLog(_)
            | Effect::SettingsScale(_)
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
            | Effect::ListRemoteHosts
            | Effect::ConnectRemoteMicrophone { .. }
            | Effect::WallpaperPreview(_)
            | Effect::WallpaperSave(_)
            | Effect::UnlockWallpapers
            | Effect::ListMicrophones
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
            | Effect::Handle(_)
            | Effect::FocusGapExpired
            | Effect::SpeechFailed { .. }
            | Effect::TranscriptReceived { .. }
            | Effect::GuideChord { .. }
            | Effect::SpeechRouted { .. }
            | Effect::SaveDestination { .. }
            | Effect::ApplyUpdate
            | Effect::ApplyRollback
            | Effect::RestartIntoUpdate
            | Effect::UpdateNotice(_)
            | Effect::Desktop(_)
            | Effect::RetrySpeech
            | Effect::PasswordSpeechIgnored => {}
        }
        None
    }

    fn dispatched_plugin_events(
        contexts: Vec<tehuti_protocol::Context>,
        events: impl IntoIterator<Item = Event>,
    ) -> Vec<Event> {
        use tehuti_core::dispatch::{Input, State, step};
        let mut state = State::new(tehuti_core::State::with_contexts(contexts));
        let mut routed = Vec::new();
        let mut session = tehuti_core::controller::State::default();
        for event in events {
            let (after_session, admitted) =
                tehuti_core::controller::step(session, tehuti_core::controller::Input::Event(event));
            session = after_session;
            for admitted_event in admitted {
                let mut input = Input::Event {
                    event: admitted_event,
                    elapsed: Duration::ZERO,
                };
                loop {
                    let (next, effects) = step(state, input);
                    state = next;
                    input = Input::Resume;
                    for effect in effects {
                        if let Some(reply) = answer(effect, &mut routed) {
                            input = reply;
                        }
                    }
                    if state.busy() == 0 {
                        break;
                    }
                }
            }
        }
        routed
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(16))]
        #[test]
        fn only_buttons_the_core_routes_cross_the_wire_and_escape_always_quits(
            focus_subscription in any::<bool>(), button_subscription in any::<bool>(), on_focus in any::<bool>(),
            plugin_apps in prop::collection::vec(prop::sample::select(vec!["test", "other"]), 0..3),
            permissions in prop::collection::vec(prop::sample::select(vec![Permission::Key, Permission::Text, Permission::Quit]), 0..10),
            consumes in any::<bool>(),
            configurations in prop::collection::vec((prop::sample::select(vec!["test", "other"]), prop::collection::hash_map(any::<ButtonName>(), any::<KeyName>(), 0..=8)), 0..3),
            events in prop::collection::vec(prop_oneof![
                (any::<ButtonName>(), any::<ButtonState>()).prop_map(|(name, state)| Event::Button { name, state }),
                (0u64..500).prop_map(|millis| Event::Tick { elapsed: Duration::from_millis(millis) }),
            ], 0..20),
        ) {
            let mut configuration = manifest();
            configuration.events = [focus_subscription.then_some(Subscription::Focus), button_subscription.then_some(Subscription::Button)].into_iter().flatten().collect();
            configuration.start = if on_focus { StartPolicy::OnFocus } else { StartPolicy::Always };
            configuration.app_ids = plugin_apps.into_iter().map(str::to_owned).collect();
            configuration.permissions = permissions;
            let starts = !on_focus || configuration.app_ids.iter().any(|app_id| app_id == "test");
            let contexts: Vec<_> = configurations.iter().map(|(app_id, mappings)| context(app_id, mappings)).collect();
            let mut harness = Harness::new(&configuration, if consumes { "quit" } else { "empty" }, 0, "json");
            harness.compositor.set_contexts(contexts.clone());
            harness.send([focus("test")]);
            if starts {
                harness.pump_until(|harness| harness.compositor.initialized_plugins() == 1 && harness.directory.path().join("replied").exists());
            }
            let chord = [button(ButtonName::Guide), button(ButtonName::Start), Event::Tick { elapsed: Duration::from_secs(3) }];
            let routable = dispatched_plugin_events(contexts, core::iter::once(focus("test")).chain(events.iter().cloned()).chain(chord.iter().cloned()));
            prop_assert!(!harness.compositor.quit_requested(), "no reply is read before the loop dispatches");
            harness.send(events);
            harness.send(chord);
            prop_assert!(harness.compositor.quit_requested(), "no plugin configuration can suppress escape");
            for _attempt in 0..10 { harness.event_loop.dispatch(Duration::from_millis(1), &mut harness.compositor).unwrap(); }
            let mut remaining = routable.iter();
            for message in harness.received() {
                match message["method"].as_str() {
                    Some("initialize") => {}
                    Some("focus") => prop_assert_eq!(&message["params"]["app_id"], "test", "only the generated focus crosses the wire"),
                    Some("button") => {
                        let wire: Event = serde_json::from_value(serde_json::json!({"type": "button", "name": message["params"]["name"], "state": message["params"]["state"]})).unwrap();
                        prop_assert!(remaining.any(|event| *event == wire), "every button on the wire is one the core routed, in order: {message}");
                    }
                    _ => prop_assert!(false, "only initialize, focus and routed buttons cross the wire (Tick never does): {message}"),
                }
            }
        }

        #[test]
        fn a_late_reply_cannot_execute_under_any_configuration(
            permissions in prop::collection::vec(prop::sample::select(vec![Permission::Key, Permission::Text, Permission::Quit]), 0..10),
            mappings in prop::collection::hash_map(any::<ButtonName>(), any::<KeyName>(), 0..=8),
            name in any::<ButtonName>(),
            button_state in any::<ButtonState>(),
        ) {
            let event = Event::Button { name, state: button_state };
            let contexts = vec![context("test", &mappings)];
            let routed = dispatched_plugin_events(contexts.clone(), [focus("test"), event.clone()]);
            prop_assume!(routed.contains(&event), "only a dispatched button gets a reply");
            let mut configuration = manifest();
            configuration.permissions = permissions;
            let mut harness = Harness::new(&configuration, "slow", 0, "json");
            harness.compositor.set_contexts(contexts);
            harness.ready();
            std::fs::remove_file(harness.directory.path().join("replied")).unwrap();
            harness.send([event]);
            harness.release_reply_after(Duration::from_secs(1));
            for _attempt in 0..3 { harness.event_loop.dispatch(Duration::from_millis(5), &mut harness.compositor).unwrap(); }
            prop_assert!(!harness.compositor.quit_requested(), "a late Quit reply is dropped even with permission");
        }
    }

    #[test]
    fn invalid_action_names_the_rejected_action_and_falls_through_once() {
        let output = text_actions(|| {
            let mut configuration = manifest();
            configuration.permissions.push(Permission::Key);
            let mut harness = Harness::new(&configuration, "invalid_action", 0, "json");
            let mappings = core::iter::once((ButtonName::East, String::from("fallback"))).collect();
            harness.compositor.set_contexts(vec![text_context(&mappings)]);
            harness.ready();
            harness.send([button(ButtonName::East)]);
            harness.pump_until(|harness| {
                harness
                    .received()
                    .iter()
                    .any(|message| message.get("error").is_some())
            });
            let received = harness.received();
            let rejection = received
                .iter()
                .find(|message| message.get("error").is_some())
                .unwrap();
            assert_eq!(rejection["jsonrpc"], "2.0");
            assert_eq!(rejection["id"], 42);
            assert_eq!(rejection["error"]["code"], -32602);
            let reason = rejection["error"]["message"].as_str().unwrap();
            assert!(reason.contains("action 0 (key)"));
            assert!(reason.contains("UnknownKey"));
            harness.send([Event::Tick {
                elapsed: Duration::from_secs(3),
            }]);
        });
        assert_eq!(output, 1, "rejection releases the captured fallback exactly once");
    }

    #[test]
    fn a_late_initialize_reply_is_refused() {
        let mut harness = Harness::new(&manifest(), "slow_initialize", 0, "json");
        harness.release_reply_after(Duration::from_millis(2100));
        for _attempt in 0..3 {
            harness
                .event_loop
                .dispatch(Duration::from_millis(5), &mut harness.compositor)
                .unwrap();
        }
        assert_eq!(
            harness.compositor.initialized_plugins(),
            0,
            "late initialize cannot activate a plugin"
        );
        harness.send([
            button(ButtonName::Guide),
            button(ButtonName::Start),
            Event::Tick {
                elapsed: Duration::from_secs(3),
            },
        ]);
        assert!(
            harness.compositor.quit_requested(),
            "input survives initialize timeout"
        );
    }

    #[test]
    fn dropping_the_loop_terminates_and_reaps_the_plugin() {
        let mut harness = Harness::new(&manifest(), "empty", 0, "json");
        harness.ready();
        let process = std::fs::read_to_string(harness.directory.path().join("pid")).unwrap();
        drop(harness);
        let started = Instant::now();
        while std::path::Path::new(&format!("/proc/{process}")).exists() {
            assert!(started.elapsed() < Duration::from_secs(2), "child must be reaped");
            std::thread::yield_now();
        }
        assert!(
            !std::path::Path::new(&format!("/proc/{process}")).exists(),
            "the plugin is terminated and reaped with its loop"
        );
    }

    #[test]
    fn replies_can_arrive_out_of_order() {
        let mut harness = Harness::new(&manifest(), "out_of_order", 0, "json");
        harness.ready();
        harness.send([button(ButtonName::East), button(ButtonName::North)]);
        harness.pump_until(|harness| harness.compositor.quit_requested());
    }

    #[test]
    fn bad_and_overlong_lines_do_not_discard_the_next_valid_reply() {
        let mut harness = Harness::new(&manifest(), "junk", 0, "json");
        harness.ready();
        harness.send([button(ButtonName::East)]);
        harness.pump_until(|harness| harness.compositor.quit_requested());
    }

    #[test]
    fn action_notices_obey_permissions_and_duplicate_replies_are_dropped() {
        for (mode, permitted, expected) in [
            ("notice", true, true),
            ("notice", false, false),
            ("duplicate", true, false),
        ] {
            let mut configuration = manifest();
            if !permitted {
                configuration.permissions.clear();
            }
            let mut harness = Harness::new(&configuration, mode, 0, "json");
            harness.ready();
            std::fs::remove_file(harness.directory.path().join("replied")).unwrap();
            harness.send([button(ButtonName::East)]);
            harness.pump_until(|harness| harness.directory.path().join("replied").exists());
            for _attempt in 0..3 {
                harness
                    .event_loop
                    .dispatch(Duration::from_millis(5), &mut harness.compositor)
                    .unwrap();
            }
            assert_eq!(
                harness.compositor.quit_requested(),
                expected,
                "notice permissions and request ownership gate actions"
            );
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(16))]
        #[test]
        fn subscriptions_bound_the_events_sent_to_every_generated_manifest(
            subscribe_button in any::<bool>(), subscribe_focus in any::<bool>(),
            names in prop::collection::vec(prop::sample::select(vec![ButtonName::East, ButtonName::West, ButtonName::North]), 1..10),
            states in prop::collection::vec(any::<bool>(), 1..10),
            app_id in prop::sample::select(vec!["test", "other"]),
        ) {
            let mut configuration = manifest();
            configuration.events = [subscribe_button.then_some(Subscription::Button), subscribe_focus.then_some(Subscription::Focus)].into_iter().flatten().collect();
            let mut harness = Harness::new(&configuration, "empty", 0, "json");
            harness.ready();
            harness.send([Event::Focus { app_id: Some(app_id.into()), title: String::new() }]);
            for (name, pressed) in names.into_iter().zip(states) {
                harness.send([Event::Button { name, state: if pressed { ButtonState::Pressed } else { ButtonState::Released } }]);
            }
            for _attempt in 0..10 { harness.event_loop.dispatch(Duration::from_millis(5), &mut harness.compositor).unwrap(); }
            let messages = harness.received();
            for message in messages {
                match message["method"].as_str() {
                    Some("initialize") => {},
                    Some("focus") => prop_assert!(subscribe_focus),
                    Some("button") => prop_assert!(subscribe_button && app_id == "test"),
                    _ => prop_assert!(false, "unsubscribed event on wire"),
                }
            }
        }
    }

    /// Counts the text actions the compositor carried out, observed as the
    /// warning each one logs when no client is focused.
    fn text_actions(run: impl FnOnce()) -> usize {
        supervision_logs(run).matches("text action skipped").count()
    }

    fn text_context(mappings: &std::collections::HashMap<ButtonName, String>) -> tehuti_protocol::Context {
        let mut source = String::from("app_id = 'test'\n[buttons]\n");
        for (name, text) in mappings {
            if *name == ButtonName::Record {
                continue;
            }
            let name = serde_json::to_value(name).unwrap();
            source = source
                + "[buttons."
                + name.as_str().unwrap()
                + "]\ntext = "
                + &toml::Value::String(text.clone()).to_string()
                + "\n";
        }
        tehuti_protocol::parse_context(&source).unwrap()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(16))]
        #[test]
        fn a_plugin_that_does_not_subscribe_to_buttons_never_changes_context_output(
            focus_subscription in any::<bool>(), on_focus in any::<bool>(), consumes in any::<bool>(),
            other_apps in prop::collection::vec(prop::sample::select(vec!["other", "third"]), 0..3),
            permissions in prop::collection::vec(prop::sample::select(vec![Permission::Key, Permission::Text, Permission::Quit]), 0..10),
            mappings in prop::collection::hash_map(any::<ButtonName>(), "[a-z]{1,8}", 0..=8),
            events in prop::collection::vec((any::<ButtonName>(), any::<ButtonState>()).prop_map(|(name, state)| Event::Button { name, state }), 0..20),
        ) {
            let mut configuration = manifest();
            configuration.events = focus_subscription.then_some(Subscription::Focus).into_iter().collect();
            configuration.start = if on_focus { StartPolicy::OnFocus } else { StartPolicy::Always };
            configuration.app_ids = core::iter::once("test").chain(other_apps).map(str::to_owned).collect();
            configuration.permissions = permissions;
            let context = text_context(&mappings);
            let with_plugin = text_actions(|| {
                let mut harness = Harness::new(&configuration, if consumes { "quit" } else { "empty" }, 0, "json");
                harness.compositor.set_contexts(vec![context.clone()]);
                harness.ready();
                harness.send(events.iter().cloned());
            });
            let without_plugin = text_actions(|| {
                let display: Display<Compositor> = Display::new().unwrap();
                let mut compositor = Compositor::new(&display.handle()).unwrap();
                compositor.set_contexts(vec![context.clone()]);
                compositor.controller_input(tehuti_core::controller::Input::Event(focus("test")));
                for event in &events { compositor.controller_input(tehuti_core::controller::Input::Event(event.clone())); }
            });
            prop_assert_eq!(with_plugin, without_plugin, "context output is the same as with no plugin installed");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(16))]
        #[test]
        fn generated_error_replies_route_like_empty_results_and_keep_the_plugin_active(
            code in any::<i64>(), message in "[a-z]{1,30}",
            mappings in prop::collection::hash_map(any::<ButtonName>(), "[a-z]{1,8}", 0..=8),
            names in prop::collection::vec(
                prop::sample::select(vec![ButtonName::East, ButtonName::West, ButtonName::North]), 1..8),
        ) {
            let configuration = manifest();
            let context = text_context(&mappings);
            let mut outputs = Vec::new();
            for mode in ["empty", "error"] {
                let output = text_actions(|| {
                    let mut harness = Harness::new(&configuration, mode, 0, "json");
                    harness.compositor.set_contexts(vec![context.clone()]);
                    harness.ready();
                    std::fs::write(harness.directory.path().join("error"),
                        serde_json::to_vec(&serde_json::json!({"code": code, "message": message})).unwrap()).unwrap();
                    for name in &names {
                        std::fs::remove_file(harness.directory.path().join("replied")).unwrap();
                        harness.send([Event::Button { name: *name, state: ButtonState::Released }, button(*name)]);
                        harness.pump_until(|harness| harness.directory.path().join("replied").exists());
                        for _attempt in 0..3 {
                            harness.event_loop.dispatch(Duration::from_millis(5), &mut harness.compositor).unwrap();
                        }
                        assert!(!harness.compositor.quit_requested(), "declines complete requests and duplicate results are ignored");
                        assert_eq!(harness.compositor.initialized_plugins(), 1, "errors keep the plugin active");
                    }
                    assert_eq!(harness.received().iter().filter(|received| received["method"] == "button" && received["params"]["state"] == "pressed").count(), names.len());
                });
                outputs.push(output);
            }
            prop_assert_eq!(outputs.first(), outputs.get(1), "error and empty replies produce the same context fallback");
        }
    }

    thread_local! {
        static CAPTURED_LOGS: RefCell<Option<Arc<Mutex<Vec<u8>>>>> = const { RefCell::new(None) };
    }

    static LOG_SUBSCRIBER: Once = Once::new();

    struct LogWriter(Option<Arc<Mutex<Vec<u8>>>>);

    impl Write for LogWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if let Some(logs) = &self.0 {
                logs.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extend_from_slice(bytes);
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct CaptureGuard(Option<Arc<Mutex<Vec<u8>>>>);

    impl CaptureGuard {
        fn install(logs: Arc<Mutex<Vec<u8>>>) -> Self {
            let previous = CAPTURED_LOGS.with(|slot| slot.borrow_mut().replace(logs));
            Self(previous)
        }
    }

    impl Drop for CaptureGuard {
        fn drop(&mut self) {
            let previous = self.0.take();
            let _restored = CAPTURED_LOGS.try_with(|slot| {
                *slot.borrow_mut() = previous;
            });
        }
    }

    fn install_log_subscriber() {
        LOG_SUBSCRIBER.call_once(|| {
            let subscriber = tracing_subscriber::fmt()
                .with_ansi(false)
                .with_writer(|| {
                    LogWriter(
                        CAPTURED_LOGS
                            .try_with(|slot| slot.borrow().clone())
                            .ok()
                            .flatten(),
                    )
                })
                .finish();
            tracing::subscriber::set_global_default(subscriber).unwrap();
            tracing::callsite::rebuild_interest_cache();
        });
    }

    pub(super) fn launches(harness: &Harness) -> Vec<String> {
        std::fs::read_to_string(harness.directory.path().join("launches"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    pub(super) fn supervision_logs(run: impl FnOnce()) -> String {
        supervision_logs_with(|_| run())
    }

    pub(super) fn supervision_logs_with(run: impl FnOnce(&dyn Fn() -> String)) -> String {
        install_log_subscriber();
        let logs = Arc::new(Mutex::new(Vec::new()));
        let guard = CaptureGuard::install(Arc::clone(&logs));
        run(&|| {
            String::from_utf8(
                logs.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone(),
            )
            .unwrap()
        });
        drop(guard);
        String::from_utf8(
            logs.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        )
        .unwrap()
    }

    #[test]
    fn consecutive_plugin_messages_do_not_warn_about_the_writer() {
        let output = supervision_logs(|| {
            let mut harness = Harness::new(&manifest(), "empty", 0, "json");
            harness.ready();
            for batch in 1..=3 {
                harness.send((0..4).map(|_| focus("test")));
                harness.pump_until(|harness| {
                    harness
                        .received()
                        .iter()
                        .filter(|message| message["method"] == "focus")
                        .count()
                        == 1 + batch * 4
                });
            }
        });
        assert!(
            !output.contains("plugin writer unavailable"),
            "consecutive messages must reach the plugin without writer warnings: {output}"
        );
    }

    #[test]
    fn crashing_processes_restart_with_exponential_backoff_without_input() {
        let output = supervision_logs(|| {
            let mut harness = Harness::with_script(&manifest(), include_str!("fixtures/plugins/crash.py"));
            let started = harness.now.get();
            harness.pump_until(|harness| launches(harness).len() >= 4);
            assert!(
                harness.now.get().saturating_duration_since(started) >= Duration::from_millis(700),
                "three restarts wait through their backoff budgets"
            );
            assert_eq!(
                harness.compositor.initialized_plugins(),
                0,
                "a crashing plugin cannot intercept input"
            );
        });
        assert!(output.contains("plugin restart scheduled"), "crashes are logged");
        for delay in ["delay_ms=100", "delay_ms=200", "delay_ms=400"] {
            assert!(output.contains(delay), "restart delay is logged: {delay}");
        }
    }

    #[test]
    fn synthetic_input_keeps_working_during_repeated_crashes_and_restarts() {
        let output = text_actions(|| {
            let mut harness = Harness::with_script(&manifest(), include_str!("fixtures/plugins/crash.py"));
            let mappings = core::iter::once((ButtonName::East, String::from("input"))).collect();
            harness.compositor.set_contexts(vec![text_context(&mappings)]);
            harness.send([focus("test")]);
            for count in 1..=4 {
                harness.pump_until(|harness| launches(harness).len() >= count);
                let started = Instant::now();
                harness.send([
                    Event::Button {
                        name: ButtonName::East,
                        state: ButtonState::Released,
                    },
                    button(ButtonName::East),
                ]);
                assert!(
                    started.elapsed() < Duration::from_millis(250),
                    "controller routing cannot wait for a plugin restart"
                );
            }
            harness.send([
                button(ButtonName::Guide),
                button(ButtonName::Start),
                Event::Tick {
                    elapsed: Duration::from_secs(3),
                },
            ]);
            assert!(harness.compositor.quit_requested(), "escape survives restarts");
        });
        assert_eq!(output, 4, "every controller event reaches its context");
    }

    #[test]
    fn hanging_decisions_expire_and_the_process_restarts() {
        let output = text_actions(|| {
            let mut harness = Harness::with_script(&manifest(), include_str!("fixtures/plugins/hang.py"));
            let names = [ButtonName::East, ButtonName::West, ButtonName::North];
            let mappings = names
                .into_iter()
                .map(|name| (name, String::from("fallback")))
                .collect();
            harness.compositor.set_contexts(vec![text_context(&mappings)]);
            harness.ready();
            for name in names {
                harness.send([button(name)]);
                harness
                    .now
                    .set(harness.now.get() + tehuti_core::plugin::BUTTON_LATENCY_BUDGET);
                harness.send([Event::Tick {
                    elapsed: Duration::from_secs(3),
                }]);
            }
            harness.pump_until(|harness| launches(harness).len() >= 2);
            harness.send([
                button(ButtonName::Guide),
                button(ButtonName::Start),
                Event::Tick {
                    elapsed: Duration::from_secs(3),
                },
            ]);
            assert!(
                harness.compositor.quit_requested(),
                "escape survives a hung plugin"
            );
        });
        assert_eq!(
            output, 3,
            "each unanswered decision releases its fallback exactly once"
        );
    }

    #[test]
    fn repeated_garbage_and_invalid_actions_are_logged_contained_and_restarted() {
        for script in [
            include_str!("fixtures/plugins/garbage.py"),
            include_str!("fixtures/plugins/invalid-actions.py"),
        ] {
            let output = supervision_logs(|| {
                let mut configuration = manifest();
                configuration.permissions.clear();
                let mut harness = Harness::with_script(&configuration, script);
                harness.ready();
                harness.send([button(ButtonName::East)]);
                harness.pump_until(|harness| launches(harness).len() >= 2);
                assert!(
                    !harness.compositor.quit_requested(),
                    "invalid messages cannot execute actions"
                );
            });
            assert!(
                output.contains("repeated invalid messages"),
                "repeated invalid messages are logged before restarting"
            );
            assert!(
                output.contains("delay_ms=100"),
                "invalid messages use restart backoff"
            );
        }
    }

    #[test]
    fn stdout_flooding_is_bounded_and_input_keeps_working() {
        for wire in [
            "x".repeat(4096),
            String::from("{\"jsonrpc\":\"2.0\",\"method\":\"actions\",\"params\":{\"actions\":[]}}\n"),
        ] {
            let output = supervision_logs(|| {
                let mut harness =
                    Harness::with_script(&manifest(), include_str!("fixtures/plugins/flood.py"));
                std::fs::write(harness.directory.path().join("wire"), &wire).unwrap();
                harness.ready();
                harness.send([button(ButtonName::East)]);
                let started = Instant::now();
                while launches(&harness).len() < 2 {
                    assert!(
                        started.elapsed() < Duration::from_secs(2),
                        "a continuous flood is terminated rather than drained forever"
                    );
                    let dispatched = Instant::now();
                    harness
                        .event_loop
                        .dispatch(Duration::from_millis(5), &mut harness.compositor)
                        .unwrap();
                    harness.send([button(ButtonName::South)]);
                    assert!(
                        dispatched.elapsed() < Duration::from_millis(250),
                        "flood callbacks leave time for controller input"
                    );
                    harness
                        .now
                        .set(harness.now.get().checked_add(dispatched.elapsed()).unwrap());
                }
                harness.send([
                    button(ButtonName::Guide),
                    button(ButtonName::Start),
                    Event::Tick {
                        elapsed: Duration::from_secs(3),
                    },
                ]);
                assert!(harness.compositor.quit_requested(), "input survives a flood");
            });
            assert!(
                output.contains("plugin stdout flood"),
                "the byte limit logs the flood"
            );
            assert!(
                output.matches("overlong plugin line dropped").count() <= 4,
                "only a bounded amount of flood data is parsed before termination"
            );
        }
    }

    #[test]
    fn unsupported_handshakes_are_logged_and_input_keeps_working() {
        for (version, encoding) in [(1, "json"), (0, "protobuf")] {
            let output = supervision_logs(|| {
                let mut harness = Harness::new(&manifest(), "quit", version, encoding);
                harness.pump_until(|harness| harness.directory.path().join("replied").exists());
                for _attempt in 0..5 {
                    harness
                        .event_loop
                        .dispatch(Duration::from_millis(5), &mut harness.compositor)
                        .unwrap();
                }
                assert_eq!(
                    harness.compositor.initialized_plugins(),
                    0,
                    "unsupported handshake is refused"
                );
                harness.send([
                    button(ButtonName::Guide),
                    button(ButtonName::Start),
                    Event::Tick {
                        elapsed: Duration::from_secs(3),
                    },
                ]);
                assert!(harness.compositor.quit_requested(), "input survives refusal");
            });
            assert!(output.contains("plugin handshake refused"), "refusal is logged");
        }
    }

    pub(super) fn speech(text: &str) -> Event {
        Event::Speech {
            text: tehuti_protocol::Text::new(text.into()).unwrap(),
        }
    }

    fn settle(harness: &mut Harness) {
        for _attempt in 0..20 {
            harness
                .event_loop
                .dispatch(Duration::from_millis(5), &mut harness.compositor)
                .unwrap();
        }
    }

    #[test]
    fn a_verb_plugin_shows_pending_without_focus_then_posts_a_reply_notice() {
        let mut configuration = manifest();
        configuration.kind = tehuti_protocol::PluginKind::Verb;
        configuration.verbs = vec!["ada".into()];
        configuration.app_ids.clear();
        configuration.events = vec![Subscription::Speech];
        configuration.permissions.clear();
        let mut harness = Harness::with_script(
            &configuration,
            include_str!("fixtures/plugins/plugin-reply-notice.py"),
        );
        harness.pump_until(|harness| harness.compositor.initialized_plugins() == 1);
        settle(&mut harness);
        assert!(has_pending_chip(&harness));
        harness.send([speech("ada review this")]);
        harness.pump_until(|harness| harness.compositor.visible_notice().is_some());
        assert_eq!(harness.compositor.visible_notice().unwrap().1, "Review complete");
        settle(&mut harness);
        assert!(!has_pending_chip(&harness));
    }

    fn has_pending_chip(harness: &Harness) -> bool {
        harness
            .compositor
            .voice_bar()
            .segments()
            .iter()
            .any(|segment| segment.text == "Ada pending")
    }

    fn reply_state_harness() -> Harness {
        let mut configuration = manifest();
        configuration.kind = tehuti_protocol::PluginKind::Verb;
        configuration.verbs = vec!["worker".into()];
        configuration.app_ids.clear();
        configuration.events = vec![Subscription::Speech];
        configuration.permissions.clear();
        let mut harness =
            Harness::with_script(&configuration, include_str!("fixtures/plugins/reply-state.py"));
        harness.pump_until(|harness| harness.compositor.initialized_plugins() == 1);
        harness
    }

    fn work_pending(harness: &Harness) -> bool {
        harness
            .compositor
            .voice_bar()
            .segments()
            .iter()
            .any(|segment| segment.text == "Work pending")
    }

    fn reply_command(harness: &mut Harness, command: &str) {
        let processed = || {
            std::fs::read_to_string(harness.directory.path().join("processed"))
                .unwrap_or_default()
                .lines()
                .count()
        };
        let expected = processed().saturating_add(1);
        harness.send([speech(&format!("worker {command}"))]);
        harness.pump_until(|harness| {
            std::fs::read_to_string(harness.directory.path().join("processed"))
                .unwrap_or_default()
                .lines()
                .count()
                == expected
        });
        settle(harness);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]

        #[test]
        fn reply_notices_and_pending_chips_follow_independent_lifetimes(
            operations in prop::collection::vec(0_u8..6, 1..6),
        ) {
            let mut harness = reply_state_harness();
            let mut pending = false;
            let mut noticed = false;
            for operation in operations {
                match operation {
                    0 => {
                        reply_command(&mut harness, "set");
                        pending = true;
                    }
                    1 => {
                        reply_command(&mut harness, "clear");
                        pending = false;
                    }
                    2 => {
                        reply_command(&mut harness, "notice");
                        noticed = true;
                    }
                    3 => reply_command(&mut harness, "malformed"),
                    4 => harness.send([focus("other")]),
                    _ => harness.send([Event::Focus {
                        app_id: None,
                        title: String::new(),
                    }]),
                }
                prop_assert_eq!(work_pending(&harness), pending);
                prop_assert_eq!(
                    harness.compositor.visible_notice().map(|(_, text)| text),
                    noticed.then(|| String::from("Work complete")),
                );
                prop_assert!(!harness.compositor.quit_requested());
            }
        }
    }

    #[test]
    fn a_failed_verb_plugin_cannot_leave_a_pending_chip_after_restart() {
        for failure in ["crash", "flood", "malformed_burst"] {
            let mut harness = reply_state_harness();
            reply_command(&mut harness, "set");
            assert!(work_pending(&harness));
            harness.send([speech(&format!("worker {failure}"))]);
            harness.pump_until(|harness| harness.compositor.initialized_plugins() == 0);
            assert!(!work_pending(&harness));
            harness.pump_until(|harness| harness.compositor.initialized_plugins() == 1);
            assert!(!work_pending(&harness));
            reply_command(&mut harness, "notice");
            assert_eq!(harness.compositor.visible_notice().unwrap().1, "Work complete");
            assert!(!work_pending(&harness));
        }
    }

    fn verb_harness(verbs: &[&str], accept: bool) -> Harness {
        let mut configuration = manifest();
        configuration.kind = tehuti_protocol::PluginKind::Verb;
        configuration.verbs = verbs.iter().map(|verb| (*verb).into()).collect();
        configuration.app_ids.clear();
        configuration.events = vec![Subscription::Speech];
        configuration.permissions = vec![Permission::Text];
        let mut harness = Harness::with_script(&configuration, include_str!("fixtures/plugins/verb.py"));
        if accept {
            std::fs::write(harness.directory.path().join("accept"), "yes").unwrap();
        }
        harness.ready();
        harness
    }

    fn verb_requests(harness: &Harness) -> Vec<String> {
        harness
            .received()
            .iter()
            .filter(|message| message["method"] == "verb")
            .map(|message| message["params"]["verb"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_verb_beats_a_context_phrase_and_an_empty_reply_routes_the_phrase() {
        for accept in [false, true] {
            let mut harness = verb_harness(&["ada"], accept);
            harness.compositor.set_contexts(vec![
                tehuti_protocol::parse_context(
                    "app_id = 'test'\n[buttons]\n[speech]\n'ada hello there' = { text = 'context' }",
                )
                .unwrap(),
            ]);
            let typed = text_actions(|| {
                harness.send([focus("test"), speech("ada hello there")]);
                harness.pump_until(|harness| !verb_requests(harness).is_empty());
                settle(&mut harness);
            });
            assert_eq!(
                verb_requests(&harness),
                ["ada"],
                "the verb plugin hears the phrase first"
            );
            assert_eq!(
                typed,
                if accept { 2 } else { 1 },
                "an accepted verb replaces the context phrase; a declined one routes it"
            );
        }
    }

    #[test]
    fn the_built_in_invoke_verb_beats_a_plugin_that_claims_it() {
        let mut harness = verb_harness(&["invoke", "ada"], true);
        let typed = text_actions(|| {
            harness.send([speech("invoke usage report"), speech("ada done")]);
            harness.pump_until(|harness| !verb_requests(harness).is_empty());
            settle(&mut harness);
        });
        assert_eq!(
            verb_requests(&harness),
            ["ada"],
            "the plugin never hears the invoke verb"
        );
        assert_eq!(
            typed, 3,
            "the built-in slash command, then the plugin's two texts"
        );
    }

    #[test]
    fn tehuti_phrases_beat_verbs() {
        let mut harness = verb_harness(&["open", "ada"], false);
        harness.send([speech("ada done")]);
        harness.pump_until(|harness| !verb_requests(harness).is_empty());
        harness.send([speech("open the terminal")]);
        settle(&mut harness);
        assert_eq!(
            verb_requests(&harness),
            ["ada"],
            "the launcher phrase stays Tehuti's"
        );
    }

    #[test]
    fn a_verb_plugin_hears_only_speech_after_its_current_verbs() {
        let mut harness = verb_harness(&["ada"], false);
        std::fs::write(harness.directory.path().join("swap"), "yes").unwrap();
        harness.send([
            button(ButtonName::East),
            speech("hello there"),
            speech("Ada, sum up the reviews"),
        ]);
        harness.pump_until(|harness| harness.directory.path().join("swapped").exists());
        settle(&mut harness);
        harness.send([speech("ada still there"), speech("Orion open the notes")]);
        harness.pump_until(|harness| {
            harness
                .received()
                .iter()
                .filter(|message| message["method"] == "verb")
                .count()
                == 2
        });
        settle(&mut harness);
        let delivered: Vec<(String, String)> = harness
            .received()
            .iter()
            .filter(|message| message["method"] != "initialize")
            .map(|message| {
                assert_eq!(message["method"], "verb", "a verb plugin hears only verbs");
                (
                    message["params"]["verb"].as_str().unwrap().to_owned(),
                    message["params"]["text"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(
            delivered,
            vec![
                ("ada".to_owned(), "sum up the reviews".to_owned()),
                ("orion".to_owned(), "open the notes".to_owned()),
            ],
            "the verb is stripped and replaced verbs stop routing"
        );
    }

    #[test]
    fn manifests_keep_each_kind_to_its_own_permissions() {
        let parse =
            |manifest: &Manifest| tehuti_protocol::parse_manifest(&serde_json::to_vec(manifest).unwrap());
        let mut application = manifest();
        assert!(parse(&application).is_ok(), "application is the default kind");
        application.verbs = vec!["ada".into()];
        assert!(
            parse(&application).is_err(),
            "an application plugin declares no verbs"
        );
        let mut verb = manifest();
        verb.kind = tehuti_protocol::PluginKind::Verb;
        verb.verbs = vec!["ada".into()];
        assert!(
            parse(&verb).is_err(),
            "a verb plugin names no applications or buttons"
        );
        verb.app_ids.clear();
        verb.events = vec![Subscription::Speech];
        verb.permissions = vec![Permission::Text];
        assert!(parse(&verb).is_ok(), "a speech-only verb plugin is valid");
        verb.verbs = vec!["two words".into()];
        assert!(parse(&verb).is_err(), "a verb is one word");
    }

    #[test]
    fn permitted_replies_execute_and_unpermitted_replies_do_not() {
        for permitted in [true, false] {
            let mut configuration = manifest();
            if !permitted {
                configuration.permissions.clear();
            }
            let mut harness = Harness::new(&configuration, "quit", 0, "json");
            harness.ready();
            std::fs::remove_file(harness.directory.path().join("replied")).unwrap();
            harness.send([button(ButtonName::East)]);
            harness.pump_until(|harness| harness.directory.path().join("replied").exists());
            for _attempt in 0..3 {
                harness
                    .event_loop
                    .dispatch(Duration::from_millis(5), &mut harness.compositor)
                    .unwrap();
            }
            assert_eq!(
                harness.compositor.quit_requested(),
                permitted,
                "permissions gate plugin actions"
            );
        }
    }
}

use core::time::Duration;
use plugins::{Harness, focus, launches, manifest, speech, supervision_logs_with};
use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, time::Instant};
use tehuti_protocol::{ButtonName, ButtonState, Event, Manifest, Permission, PluginKind, Subscription};

const SCRIPT: &str = include_str!("fixtures/plugins/reload.py");

fn write_executable(path: &Path, version: &str) {
    fs::write(path, SCRIPT.replace("original", version)).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn write_manifest(directory: &Path, name: &str, config: &Manifest) {
    fs::write(directory.join(name), serde_json::to_vec(config).unwrap()).unwrap();
}

impl Harness {
    fn running(config: &Manifest, with_peer: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        write_executable(&root.join(&config.executable), "original");
        write_manifest(root, "plugin.json", config);
        if with_peer {
            let mut peer = manifest();
            peer.executable = "peer.py".into();
            write_executable(&root.join("peer.py"), "peer");
            write_manifest(root, "peer.json", &peer);
        }
        let mut harness = Self::from_directory(directory);
        let count = if with_peer { 2 } else { 1 };
        harness.pump_until(|test| test.compositor.initialized_plugins() == count);
        harness
    }

    fn messages(&self, plugin: &str, method: &str) -> Vec<Value> {
        let log = fs::read_to_string(self.directory.path().join(format!("{plugin}.log"))).unwrap_or_default();
        log.split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|message| message["method"] == method)
            .collect()
    }

    fn pid(&self, plugin: &str) -> u64 {
        self.messages(plugin, "initialize").last().unwrap()["pid"]
            .as_u64()
            .unwrap()
    }

    fn replace(&self, plugin: &str) {
        let path = self.directory.path().join(format!("{plugin}.py"));
        let staged = path.with_extension("new");
        write_executable(&staged, "replacement");
        fs::rename(staged, path).unwrap();
    }

    fn wait_for_restart(&mut self, plugin: &str, count: usize) {
        let old = self.pid(plugin);
        self.pump_until(|test| test.compositor.initialized_plugins() == count && test.pid(plugin) != old);
        assert!(
            !Path::new(&format!("/proc/{old}")).exists(),
            "the old process was reaped"
        );
    }

    fn map_window(&mut self) -> recording_client::Client {
        tehuti::driver::headless_output(&self.display.handle(), &mut self.compositor).unwrap();
        let client = recording_client::Client::new(&self.display, false);
        client.paint(&mut self.display, &mut self.compositor, [0, 0, 255, 255]);
        client
    }

    fn status_is(&self, text: &str) -> bool {
        self.compositor
            .voice_bar()
            .segments()
            .iter()
            .any(|chip| chip.text == text)
    }

    fn south_consumed(&mut self) -> bool {
        let pressed = self
            .compositor
            .virtual_pad_button(ButtonName::South, ButtonState::Pressed);
        assert_eq!(
            pressed,
            self.compositor
                .virtual_pad_button(ButtonName::South, ButtonState::Released)
        );
        pressed
    }
}

#[test]
fn a_plugin_with_a_desktop_ending_gets_its_focus_event() {
    let mut config = manifest();
    config.app_ids = vec!["org.example.App.desktop".into()];
    config.start = tehuti_protocol::StartPolicy::OnFocus;
    let directory = tempfile::tempdir().unwrap();
    write_executable(&directory.path().join(&config.executable), "original");
    write_manifest(directory.path(), "plugin.json", &config);
    let mut harness = Harness::from_directory(directory);
    harness.send([focus("org.example.App")]);
    harness.pump_until(|test| !test.messages("plugin", "focus").is_empty());
    assert_eq!(
        harness.messages("plugin", "focus")[0]["params"]["app_id"],
        "org.example.App"
    );
    harness.send([focus("org.example.app"), focus("org.example.App.desktop")]);
    harness.pump_until(|test| test.messages("plugin", "focus").len() >= 2);
    assert_eq!(
        harness.messages("plugin", "focus")[1]["params"]["app_id"],
        "org.example.App.desktop"
    );
}

#[test]
fn replacing_a_plugin_executable_restarts_only_that_plugin() {
    let mut harness = Harness::running(&manifest(), true);
    let peer = harness.pid("peer");
    fs::write(
        harness.directory.path().join("plugin.py"),
        SCRIPT.replace("original", "rewritten"),
    )
    .unwrap();
    harness.wait_for_restart("plugin", 2);
    assert_eq!(
        harness.messages("plugin", "initialize")[1]["version"],
        "rewritten"
    );
    harness.send([focus("test")]);
    harness.pump_until(|test| !test.messages("peer", "focus").is_empty());
    assert_eq!(harness.messages("peer", "focus")[0]["pid"], peer);
    assert_eq!(harness.messages("peer", "initialize").len(), 1);
}

#[test]
fn a_changed_manifest_restarts_that_plugin() {
    let mut config = manifest();
    config.app_ids.push("second".into());
    let mut harness = Harness::running(&config, false);
    config.events = vec![Subscription::Button];
    config.permissions.clear();
    config.app_ids = vec!["second".into(), "test".into(), "test".into()];
    write_manifest(harness.directory.path(), "plugin.json", &config);
    harness.wait_for_restart("plugin", 1);
    let replacement = harness.pid("plugin");
    assert_ne!(harness.messages("plugin", "initialize")[0]["pid"], replacement);
    harness.send([
        focus("test"),
        Event::Button {
            name: ButtonName::East,
            state: ButtonState::Pressed,
        },
    ]);
    harness.pump_until(|test| {
        test.messages("plugin", "button")
            .iter()
            .any(|message| message["pid"] == replacement)
    });
    assert!(
        !harness
            .messages("plugin", "focus")
            .iter()
            .any(|message| message["pid"] == replacement)
    );
}

#[test]
fn a_manifest_can_point_to_an_executable_installed_later() {
    let mut config = manifest();
    let mut harness = Harness::running(&config, true);
    let original = harness.pid("plugin");
    config.executable = "./bin/next.py".into();
    write_manifest(harness.directory.path(), "plugin.json", &config);
    harness.replace("peer");
    harness.wait_for_restart("peer", 2);
    assert_eq!(harness.pid("plugin"), original);

    fs::create_dir(harness.directory.path().join("bin")).unwrap();
    write_executable(&harness.directory.path().join("bin/next.py"), "new path");
    harness.pump_until(|test| {
        test.compositor.initialized_plugins() == 2 && !test.messages("bin/next", "initialize").is_empty()
    });
    assert!(!Path::new(&format!("/proc/{original}")).exists());
    harness.replace("bin/next");
    harness.wait_for_restart("bin/next", 2);
    assert_eq!(
        harness.messages("bin/next", "initialize")[1]["version"],
        "replacement"
    );
}

#[test]
fn a_reload_preserves_the_last_completed_value_of_each_unchanged_adjuster() {
    use tehuti_core::dispatch::Sticks;

    let tap = |name| [ButtonState::Pressed, ButtonState::Released].map(|state| Event::Button { name, state });
    let raise = |harness: &mut Harness| {
        harness.compositor.sample_sticks(Sticks {
            left: (0, -1000),
            right: (0, 0),
        });
        harness.send([Event::Tick {
            elapsed: core::time::Duration::from_millis(100),
        }]);
        harness.compositor.sample_sticks(Sticks::default());
    };
    let mut config = manifest();
    config.adjusters = serde_json::from_value(serde_json::json!([
        {"name": "contrast", "minimum": 0, "maximum": 200, "value": 80}
    ]))
    .unwrap();
    let mut harness = Harness::running(&config, false);
    harness.send([focus("test"), speech("contrast")]);
    assert_eq!(harness.compositor.adjuster().unwrap().value(), 80);
    raise(&mut harness);
    assert_eq!(harness.compositor.adjuster().unwrap().value(), 90);
    harness.send(tap(ButtonName::South));
    assert!(harness.compositor.adjuster().is_none());

    harness.replace("plugin");
    harness.wait_for_restart("plugin", 1);
    harness.send([speech("contrast")]);
    assert_eq!(harness.compositor.adjuster().unwrap().value(), 90);
    raise(&mut harness);
    assert_eq!(harness.compositor.adjuster().unwrap().value(), 100);
    harness.send(tap(ButtonName::East));
    assert!(harness.compositor.adjuster().is_none());

    config.adjusters.insert(
        0,
        serde_json::from_value(serde_json::json!({
            "name": "gamma", "minimum": 0, "maximum": 200, "value": 20
        }))
        .unwrap(),
    );
    write_manifest(harness.directory.path(), "plugin.json", &config);
    harness.wait_for_restart("plugin", 1);
    harness.send([speech("contrast")]);
    assert_eq!(harness.compositor.adjuster().unwrap().value(), 90);
    harness.send(tap(ButtonName::East));
    harness.send([speech("gamma")]);
    assert_eq!(harness.compositor.adjuster().unwrap().value(), 20);
}

#[test]
fn a_reloaded_plugin_receives_the_current_focus() {
    let mut config = manifest();
    config.app_ids = vec!["org.example.Game".into()];
    let mut harness = Harness::running(&config, false);
    let client = harness.map_window();
    harness.pump_until(|test| {
        test.messages("plugin", "focus").last().is_some_and(|message| {
            message["pid"] == test.pid("plugin") && message["params"]["app_id"] == "org.example.Game"
        })
    });
    harness.replace("plugin");
    harness.wait_for_restart("plugin", 1);
    let new = harness.pid("plugin");
    harness.pump_until(|test| {
        test.messages("plugin", "focus")
            .iter()
            .any(|message| message["pid"] == new)
    });
    let notices = harness.messages("plugin", "focus");
    assert_eq!(
        notices.last().unwrap()["params"],
        serde_json::json!({
            "app_id": "org.example.Game", "title": "Recording test"
        })
    );
    client.finish();
}

#[test]
fn a_reloaded_plugin_loses_its_pad_overrides_and_status() {
    let mut harness = Harness::running(&manifest(), false);
    harness.send([
        focus("test"),
        Event::Button {
            name: ButtonName::East,
            state: ButtonState::Pressed,
        },
    ]);
    harness.pump_until(|test| test.status_is("original"));
    assert!(harness.south_consumed());
    harness.replace("plugin");
    harness.wait_for_restart("plugin", 1);
    assert!(!harness.status_is("original") && !harness.status_is("replacement"));
    assert!(!harness.south_consumed());
    harness.send([Event::Button {
        name: ButtonName::East,
        state: ButtonState::Released,
    }]);
    harness.pump_until(|test| test.status_is("replacement"));
    assert!(harness.south_consumed());
}

fn named_plugin() -> Manifest {
    let mut config = manifest();
    config.plugin_id = Some("org.example.plugin".into());
    config
}

fn restart(harness: &mut Harness, plugin: &str) -> Result<Value, String> {
    let words = ["plugin", "restart", plugin].map(str::to_owned);
    let command = tehuti::ctl_cli::parse(&words)?;
    let directory = harness.directory.path().to_owned();
    let response = harness.compositor.control(command, &directory)?;
    Ok(response.ready().unwrap())
}

fn assert_restart_refused(harness: &mut Harness, plugin: &str, reason: &str) {
    assert_eq!(restart(harness, plugin), Err(reason.into()));
    let refused = Instant::now();
    harness.pump_until(|_| refused.elapsed() > Duration::from_millis(100));
}

#[test]
fn ctl_plugin_restart_starts_a_new_process() {
    let mut harness = Harness::running(&named_plugin(), true);
    let peer = harness.pid("peer");
    assert_eq!(
        restart(&mut harness, "org.example.plugin").unwrap(),
        serde_json::json!({"id": "org.example.plugin"})
    );
    harness.wait_for_restart("plugin", 2);
    harness.send([focus("test")]);
    let plugin = harness.pid("plugin");
    for (name, pid) in [("plugin", plugin), ("peer", peer)] {
        harness.pump_until(|test| {
            test.messages(name, "focus")
                .last()
                .is_some_and(|message| message["params"]["app_id"] == "test" && message["pid"] == pid)
        });
    }
    assert_eq!(harness.messages("plugin", "initialize").len(), 2);
    assert_eq!(harness.messages("peer", "initialize").len(), 1);
}

#[test]
fn ctl_plugin_restart_skips_the_failure_wait() {
    let _output = supervision_logs_with(|logs| {
        let mut harness = Harness::with_script(&named_plugin(), include_str!("fixtures/plugins/crash.py"));
        let waits = || logs().matches("plugin restart backoff").count();
        harness.pump_until(|test| launches(test).len() == 2 && waits() == 2);
        let _reply = restart(&mut harness, "org.example.plugin").unwrap();
        harness.pump(Duration::ZERO, |test| launches(test).len() == 3 && waits() == 3);
    });
}

#[test]
fn ctl_plugin_restart_is_not_spent_by_an_automatic_retry() {
    let _output = supervision_logs_with(|logs| {
        let mut harness = Harness::with_script(&named_plugin(), include_str!("fixtures/plugins/crash.py"));
        let waits = || logs().matches("plugin restart backoff").count();
        harness.pump_until(|_| waits() == 1);
        fs::remove_file(harness.directory.path().join("plugin.py")).unwrap();
        let _reply = restart(&mut harness, "org.example.plugin").unwrap();
        harness.tick_without_events(Duration::from_secs(60));
        assert_eq!(waits(), 1, "only the restart itself starts the plugin");
        harness.pump(Duration::ZERO, |_| waits() == 2);
        assert!(
            logs()
                .lines()
                .rfind(|line| line.contains("plugin restart backoff"))
                .is_some_and(|line| line.contains("delay_ms=100")),
            "the restart begins with the shortest wait"
        );
    });
}

#[test]
fn ctl_plugin_restart_refuses_an_unknown_name() {
    let mut harness = Harness::running(&named_plugin(), true);
    let original = harness.pid("plugin");
    assert_restart_refused(&mut harness, "org.example.absent", "unknown plugin");
    harness.send([focus("test")]);
    for plugin in ["plugin", "peer"] {
        harness.pump_until(|test| !test.messages(plugin, "focus").is_empty());
        assert_eq!(harness.messages(plugin, "initialize").len(), 1);
    }
    assert_eq!(harness.pid("plugin"), original);
}

#[test]
fn ctl_plugin_restart_clears_pad_overrides() {
    let mut harness = Harness::running(&named_plugin(), false);
    let east = |state| Event::Button {
        name: ButtonName::East,
        state,
    };
    harness.send([focus("test"), east(ButtonState::Pressed)]);
    harness.pump_until(|test| test.status_is("original"));
    assert!(harness.south_consumed());
    let _reply = restart(&mut harness, "org.example.plugin").unwrap();
    harness.wait_for_restart("plugin", 1);
    assert!(!harness.status_is("original"));
    assert!(!harness.south_consumed());
    harness.send([east(ButtonState::Released)]);
    harness.pump_until(|test| test.status_is("original"));
    assert!(harness.south_consumed());
}

#[test]
fn ctl_plugin_restart_drops_unread_messages_of_the_old_process() {
    let directory = tempfile::tempdir().unwrap();
    let executable = directory.path().join("plugin.py");
    write_executable(&executable, "original");
    let script = fs::read_to_string(&executable).unwrap();
    fs::write(
        &executable,
        script + "        log.with_suffix(\".sent\").touch()\n",
    )
    .unwrap();
    write_manifest(directory.path(), "plugin.json", &named_plugin());
    let mut harness = Harness::from_directory(directory);
    harness.pump_until(|test| test.compositor.initialized_plugins() == 1);
    harness.send([
        focus("test"),
        Event::Button {
            name: ButtonName::East,
            state: ButtonState::Pressed,
        },
    ]);
    harness.dispatch_once();
    let sent = harness.directory.path().join("plugin.sent");
    let started = Instant::now();
    while !sent.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "plugin did not answer"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let _reply = restart(&mut harness, "org.example.plugin").unwrap();
    harness.dispatch_once();
    harness.pump_until(|test| {
        test.compositor.initialized_plugins() == 1 && test.messages("plugin", "initialize").len() == 2
    });
    assert!(!harness.south_consumed());
}

#[test]
fn ctl_plugin_restart_ignores_overrides_an_exited_process_left_unread() {
    let directory = tempfile::tempdir().unwrap();
    let executable = directory.path().join("plugin.py");
    write_executable(&executable, "original");
    let script = fs::read_to_string(&executable).unwrap();
    fs::write(&executable, script + "        sys.exit()\n").unwrap();
    write_manifest(directory.path(), "plugin.json", &named_plugin());
    let mut harness = Harness::from_directory(directory);
    harness.pump_until(|test| test.compositor.initialized_plugins() == 1);
    let stat = format!("/proc/{}/stat", harness.pid("plugin"));
    harness.send([
        focus("test"),
        Event::Button {
            name: ButtonName::East,
            state: ButtonState::Pressed,
        },
    ]);
    harness.dispatch_once();
    let started = Instant::now();
    while !fs::read_to_string(&stat).unwrap().contains(") Z ") {
        assert!(started.elapsed() < Duration::from_secs(5), "plugin did not exit");
        std::thread::sleep(Duration::from_millis(5));
    }
    harness.dispatch_once();
    let _reply = restart(&mut harness, "org.example.plugin").unwrap();
    harness.pump_until(|test| {
        test.compositor.initialized_plugins() == 1 && test.messages("plugin", "initialize").len() == 2
    });
    assert!(!harness.south_consumed());
}

#[test]
fn ctl_plugin_restart_keeps_the_renewed_approval_warning() {
    let _output = supervision_logs_with(|logs| {
        let mut config = named_plugin();
        let mut harness = Harness::running(&config, false);
        config.permissions.push(Permission::Text);
        write_manifest(harness.directory.path(), "plugin.json", &config);
        let started = Instant::now();
        while !logs().contains("renewed approval") {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "the refused change was not reported"
            );
            let _reply = restart(&mut harness, "org.example.plugin").unwrap();
            harness.dispatch_once();
        }
    });
}

#[test]
fn ctl_plugin_restart_refuses_a_shared_id() {
    let directory = tempfile::tempdir().unwrap();
    for name in ["plugin", "peer"] {
        let mut config = named_plugin();
        config.executable = format!("{name}.py");
        write_executable(&directory.path().join(&config.executable), name);
        write_manifest(directory.path(), &format!("{name}.json"), &config);
    }
    let mut harness = Harness::from_directory(directory);
    harness.pump_until(|test| test.compositor.initialized_plugins() == 2);
    assert_restart_refused(&mut harness, "org.example.plugin", "several plugins have this id");
    harness.send([focus("test")]);
    for plugin in ["plugin", "peer"] {
        harness.pump_until(|test| !test.messages(plugin, "focus").is_empty());
        assert_eq!(harness.messages(plugin, "initialize").len(), 1);
    }
}

#[test]
fn ctl_plugin_restart_refuses_a_plugin_that_never_started() {
    let mut config = named_plugin();
    config.app_ids.clear();
    config.start = tehuti_protocol::StartPolicy::OnFocus;
    let directory = tempfile::tempdir().unwrap();
    write_executable(&directory.path().join(&config.executable), "original");
    write_manifest(directory.path(), "plugin.json", &config);
    let mut harness = Harness::from_directory(directory);
    assert_eq!(
        restart(&mut harness, "org.example.plugin"),
        Err("the plugin has not started".into())
    );
    let refused = Instant::now();
    harness.pump_until(|_| refused.elapsed() > Duration::from_millis(500));
    assert!(!harness.directory.path().join("plugin.log").exists());
}

#[test]
fn ctl_plugin_restart_waits_for_an_open_prompt() {
    use tehuti_core::choice::{Choice, Entry, Outcome};
    let mut harness = Harness::running(&named_plugin(), false);
    harness
        .compositor
        .open_choice(Choice::yes_no("Approve?", Entry::new("Yes"), Entry::new("No")));
    assert_restart_refused(&mut harness, "org.example.plugin", "a menu or approval is open");
    assert_eq!(harness.compositor.choice().unwrap().outcome(), Outcome::Pending);
    harness.send([focus("test")]);
    harness.pump_until(|test| !test.messages("plugin", "focus").is_empty());
    assert_eq!(harness.messages("plugin", "initialize").len(), 1);
}

#[test]
fn an_unrelated_file_change_leaves_the_plugin_running() {
    let mut harness = Harness::running(&manifest(), true);
    let original = harness.pid("plugin");
    write_executable(&harness.directory.path().join("plugin.py.bak"), "unrelated");
    write_manifest(harness.directory.path(), "unrelated.json", &manifest());
    harness.replace("peer");
    harness.wait_for_restart("peer", 2);
    harness.send([focus("test")]);
    harness.pump_until(|test| {
        test.messages("plugin", "focus").last().is_some_and(|message| {
            message["pid"] == test.pid("plugin") && message["params"]["app_id"] == "test"
        })
    });
    assert_eq!(harness.messages("plugin", "focus")[0]["pid"], original);
    assert_eq!(harness.messages("plugin", "initialize").len(), 1);
}

#[test]
fn a_reload_leaves_windows_and_other_plugins_untouched() {
    let mut harness = Harness::running(&manifest(), true);
    let client = harness.map_window();
    let window = harness.compositor.layout_snapshot().focused_window.unwrap();
    let peer = harness.pid("peer");
    harness.replace("plugin");
    harness.wait_for_restart("plugin", 2);
    client.paint(&mut harness.display, &mut harness.compositor, [255, 0, 0, 255]);
    assert_eq!(harness.compositor.space.elements().count(), 1);
    assert_eq!(harness.compositor.layout_snapshot().focused_window, Some(window));
    assert_eq!(harness.pid("peer"), peer);
    assert_eq!(harness.messages("peer", "initialize").len(), 1);
    client.finish();
}

#[test]
fn a_manifest_changing_kind_or_scope_keeps_the_running_plugin() {
    for change in 0..4 {
        let change_kind = change == 1;
        let output = plugins::supervision_logs_with(|logs| {
            let mut config = manifest();
            config.plugin_id = Some("my-plugin".into());
            if change_kind {
                config.app_ids.clear();
            }
            let mut harness = Harness::running(&config, true);
            let original = harness.pid("plugin");
            if change_kind {
                config.kind = PluginKind::Verb;
                config.verbs = vec!["worker".into()];
                config.events = vec![Subscription::Speech];
                config.permissions = vec![Permission::Text];
            } else if change == 0 {
                config.app_ids = vec!["other".into()];
            } else if change == 2 {
                config.permissions.push(Permission::Text);
            } else {
                config.events.push(Subscription::Speech);
            }
            write_manifest(harness.directory.path(), "plugin.json", &config);
            harness.replace("peer");
            harness.wait_for_restart("peer", 2);
            harness.pump_until(|_| logs().contains("renewed approval"));
            assert_eq!(harness.pid("plugin"), original);
            assert_eq!(harness.messages("plugin", "initialize").len(), 1);
            if !change_kind {
                harness.send([
                    focus("other"),
                    Event::Focus {
                        app_id: Some("test".into()),
                        title: "after the edit".into(),
                    },
                ]);
                harness.pump_until(|test| {
                    test.messages("plugin", "focus")
                        .iter()
                        .any(|message| message["params"]["title"] == "after the edit")
                });
                let notices = harness.messages("plugin", "focus");
                assert!(
                    notices
                        .iter()
                        .all(|message| message["pid"] == original && message["params"]["app_id"] == "test"),
                    "{notices:?}"
                );
            }
        });
        assert!(
            output
                .lines()
                .any(|line| line.contains("my-plugin") && line.contains("renewed approval")),
            "{output}"
        );
    }
}

#[test]
fn a_capture_sees_a_line_that_another_thread_logged_first() {
    fn emit(line: &str) {
        tracing::warn!("{line}");
    }

    let output = plugins::supervision_logs(|| {
        std::thread::spawn(|| emit("same probe line")).join().unwrap();
        emit("same probe line");
    });
    assert_eq!(
        output.matches("same probe line").count(),
        1,
        "capture holds only the capturing thread's line: {output}"
    );
}

#[test]
fn captures_on_two_threads_hold_only_their_own_lines() {
    fn emit(line: &str) {
        tracing::warn!("{line}");
    }

    std::thread::spawn(|| emit("uncaptured before")).join().unwrap();

    let entered = &std::sync::Barrier::new(3);
    let uncaptured_logged = &std::sync::Barrier::new(3);
    let both_logged = &std::sync::Barrier::new(2);

    let (first_logs, second_logs) = std::thread::scope(|scope| {
        let spawn_capture = |line: &'static str| {
            scope.spawn(move || {
                plugins::supervision_logs(|| {
                    let _entered = entered.wait();
                    let _after_uncaptured = uncaptured_logged.wait();
                    emit(line);
                    let _done = both_logged.wait();
                })
            })
        };
        let first = spawn_capture("first thread line");
        let second = spawn_capture("second thread line");

        let _entered = entered.wait();
        emit("uncaptured during");
        let _after_uncaptured = uncaptured_logged.wait();

        (first.join().unwrap(), second.join().unwrap())
    });

    assert_eq!(
        first_logs.matches("first thread line").count(),
        1,
        "first capture holds its own line once: {first_logs}"
    );
    assert!(
        !first_logs.contains("second thread line") && !first_logs.contains("uncaptured"),
        "first capture holds only its own line: {first_logs}"
    );
    assert_eq!(
        second_logs.matches("second thread line").count(),
        1,
        "second capture holds its own line once: {second_logs}"
    );
    assert!(
        !second_logs.contains("first thread line") && !second_logs.contains("uncaptured"),
        "second capture holds only its own line: {second_logs}"
    );
}

#[test]
fn a_deferred_manifest_does_not_swallow_an_executable_change() {
    let mut config = manifest();
    let mut harness = Harness::running(&config, false);
    config.permissions.push(Permission::Text);
    write_manifest(harness.directory.path(), "plugin.json", &config);
    harness.replace("plugin");
    harness.wait_for_restart("plugin", 1);
    assert_eq!(
        harness.messages("plugin", "initialize")[1]["version"],
        "replacement"
    );
}

#[expect(
    clippy::redundant_pub_crate,
    reason = "unreachable_pub rejects bare pub in a private test module, so pub(super) is the only form both lints accept"
)]
mod key_text_gap {
    use core::sync::atomic::{AtomicBool, Ordering};
    use core::time::Duration;
    use smithay::reexports::{calloop::EventLoop, wayland_server::Display};
    use std::{
        io::Write,
        os::{
            fd::AsFd,
            unix::{fs::PermissionsExt, net::UnixStream},
        },
        path::Path,
        rc::Rc,
        sync::{Arc, Mutex},
        thread,
        time::Instant,
    };
    use tehuti::{
        plugins::install_with_clock,
        state::{ClientState, Compositor},
    };
    use tehuti_protocol::{Manifest, Permission, PluginKind, StartPolicy, Subscription};
    use wayland_client::{
        Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{
            wl_buffer::WlBuffer,
            wl_compositor::WlCompositor,
            wl_keyboard::{self, KeyState, WlKeyboard},
            wl_output::WlOutput,
            wl_registry::WlRegistry,
            wl_seat::WlSeat,
            wl_shm::{self, WlShm},
            wl_shm_pool::WlShmPool,
            wl_surface::WlSurface,
        },
    };
    use wayland_protocols::{
        wp::text_input::zv3::client::{
            zwp_text_input_manager_v3::ZwpTextInputManagerV3,
            zwp_text_input_v3::{self, ZwpTextInputV3},
        },
        xdg::shell::client::{
            xdg_surface::{self, XdgSurface},
            xdg_toplevel::XdgToplevel,
            xdg_wm_base::{self, XdgWmBase},
        },
    };

    const KEY_A: u32 = 30;
    const KEY_B: u32 = 48;
    const MIN_GAP: Duration = Duration::from_millis(40);

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) enum Seen {
        Key(u32),
        Text(String),
    }

    struct ClientApp {
        pending_text: String,
        acked: bool,
        events: Arc<Mutex<Vec<(Instant, Seen)>>>,
    }

    impl Dispatch<WlRegistry, GlobalListContents> for ClientApp {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: <WlRegistry as wayland_client::Proxy>::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<XdgWmBase, ()> for ClientApp {
        fn event(
            _: &mut Self,
            wm_base: &XdgWmBase,
            event: xdg_wm_base::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping { serial } = event {
                wm_base.pong(serial);
            }
        }
    }

    impl Dispatch<XdgSurface, ()> for ClientApp {
        fn event(
            app: &mut Self,
            surface: &XdgSurface,
            event: xdg_surface::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure { serial } = event {
                surface.ack_configure(serial);
                app.acked = true;
            }
        }
    }

    impl Dispatch<WlKeyboard, ()> for ClientApp {
        fn event(
            app: &mut Self,
            _: &WlKeyboard,
            event: wl_keyboard::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(KeyState::Pressed),
                ..
            } = event
            {
                app.events.lock().unwrap().push((Instant::now(), Seen::Key(key)));
            }
        }
    }

    impl Dispatch<ZwpTextInputV3, ()> for ClientApp {
        fn event(
            app: &mut Self,
            _: &ZwpTextInputV3,
            event: zwp_text_input_v3::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let zwp_text_input_v3::Event::CommitString { text: Some(text) } = &event {
                app.pending_text.push_str(text);
            }
            if matches!(event, zwp_text_input_v3::Event::Done { .. }) && !app.pending_text.is_empty() {
                let text = core::mem::take(&mut app.pending_text);
                app.events
                    .lock()
                    .unwrap()
                    .push((Instant::now(), Seen::Text(text)));
            }
        }
    }

    delegate_noop!(ClientApp: ignore WlSurface);
    delegate_noop!(ClientApp: ignore WlCompositor);
    delegate_noop!(ClientApp: ignore WlOutput);
    delegate_noop!(ClientApp: ignore WlSeat);
    delegate_noop!(ClientApp: ignore WlShm);
    delegate_noop!(ClientApp: ignore WlShmPool);
    delegate_noop!(ClientApp: ignore WlBuffer);
    delegate_noop!(ClientApp: ignore XdgToplevel);
    delegate_noop!(ClientApp: ignore ZwpTextInputManagerV3);

    pub(super) struct InputClient {
        events: Arc<Mutex<Vec<(Instant, Seen)>>>,
        stop: Arc<AtomicBool>,
        ready: Arc<AtomicBool>,
        thread: thread::JoinHandle<()>,
    }

    fn paint_surface(shm: &WlShm, surface: &WlSurface, handle: &QueueHandle<ClientApp>) {
        let (width, height) = (16_i32, 16_i32);
        let stride = width.saturating_mul(4);
        let bytes = stride.saturating_mul(height);
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&vec![0xff_u8; usize::try_from(bytes).unwrap()])
            .unwrap();
        let pool = shm.create_pool(file.as_fd(), bytes, handle, ());
        let buffer = pool.create_buffer(0, width, height, stride, wl_shm::Format::Argb8888, handle, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, width, height);
        surface.commit();
    }

    fn run_client(
        stream: UnixStream,
        events: Arc<Mutex<Vec<(Instant, Seen)>>>,
        stop: &AtomicBool,
        ready: &AtomicBool,
    ) {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<ClientApp>(&connection).unwrap();
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 2..=6, ()).unwrap();
        let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
        let seat: WlSeat = globals.bind(&handle, 1..=7, ()).unwrap();
        let manager: ZwpTextInputManagerV3 = globals.bind(&handle, 1..=1, ()).unwrap();
        let _keyboard = seat.get_keyboard(&handle, ());
        let text_input = manager.get_text_input(&seat, &handle, ());
        let surface = compositor.create_surface(&handle, ());
        let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
        let toplevel = xdg.get_toplevel(&handle, ());
        toplevel.set_app_id("test".into());
        toplevel.set_title("Key text gap test".into());
        surface.commit();
        let mut app = ClientApp {
            pending_text: String::new(),
            acked: false,
            events,
        };
        while !app.acked {
            let _dispatched = queue.roundtrip(&mut app).unwrap();
        }
        paint_surface(&shm, &surface, &handle);
        let _mapped = queue.roundtrip(&mut app).unwrap();
        text_input.enable();
        text_input.commit();
        let _enabled = queue.roundtrip(&mut app).unwrap();
        ready.store(true, Ordering::Release);
        while !stop.load(Ordering::Acquire) {
            drop(connection.flush());
            if let Some(guard) = queue.prepare_read() {
                let conn_fd = guard.connection_fd();
                let mut fds = [rustix::event::PollFd::new(&conn_fd, rustix::event::PollFlags::IN)];
                if let Ok(ready_fds) = rustix::event::poll(
                    &mut fds,
                    Some(&rustix::event::Timespec {
                        tv_sec: 0,
                        tv_nsec: 2_000_000,
                    }),
                ) && ready_fds > 0
                {
                    drop(guard.read());
                }
            }
            drop(queue.dispatch_pending(&mut app));
        }
    }

    impl InputClient {
        fn start(display: &Display<Compositor>) -> Self {
            let (server, stream) = UnixStream::pair().unwrap();
            let _client = display
                .handle()
                .insert_client(server, Arc::new(ClientState::default()))
                .unwrap();
            let events = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(AtomicBool::new(false));
            let ready = Arc::new(AtomicBool::new(false));
            let client_events = Arc::clone(&events);
            let client_stop = Arc::clone(&stop);
            let client_ready = Arc::clone(&ready);
            let thread =
                thread::spawn(move || run_client(stream, client_events, &client_stop, &client_ready));
            Self {
                events,
                stop,
                ready,
                thread,
            }
        }

        pub(super) fn seen(&self) -> Vec<(Instant, Seen)> {
            self.events.lock().unwrap().clone()
        }

        pub(super) fn finish(self) {
            self.stop.store(true, Ordering::Release);
            self.thread.join().unwrap();
        }
    }

    fn write_plugin(dir: &Path, name: &str, script: &str) {
        let executable = dir.join(format!("{name}.py"));
        std::fs::write(&executable, script).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        let manifest = Manifest {
            adjusters: Vec::new(),
            plugin_id: Some(name.into()),
            author: None,
            security_contact: None,
            kind: PluginKind::Application,
            verbs: Vec::new(),
            executable: format!("./{name}.py"),
            app_ids: vec!["test".into()],
            events: vec![Subscription::Focus],
            start: StartPolicy::Always,
            permissions: vec![Permission::Key, Permission::Text],
        };
        std::fs::write(
            dir.join(format!("{name}.json")),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
    }

    fn make_fifo(path: &Path) {
        rustix::fs::mknodat(
            rustix::fs::CWD,
            path,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            0,
        )
        .unwrap();
    }

    fn setup(
        plugins: &[(&str, &str)],
        fifos: &[&str],
    ) -> (
        tempfile::TempDir,
        Display<Compositor>,
        Compositor,
        EventLoop<'static, Compositor>,
        InputClient,
    ) {
        let directory = tempfile::tempdir().unwrap();
        for fifo in fifos {
            make_fifo(&directory.path().join(fifo));
        }
        for (name, script) in plugins {
            write_plugin(directory.path(), name, script);
        }
        let mut display = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        let client = InputClient::start(&display);
        let started = Instant::now();
        while !client.ready.load(Ordering::Acquire) {
            assert!(started.elapsed() < Duration::from_secs(5), "client did not map");
            let _dispatched = display.dispatch_clients(&mut compositor).unwrap();
            compositor.space.refresh();
            display.flush_clients().unwrap();
            thread::sleep(Duration::from_millis(1));
        }
        let event_loop = EventLoop::try_new().unwrap();
        let clock: Rc<dyn Fn() -> Instant> = Rc::new(Instant::now);
        compositor.set_clock(clock.clone());
        compositor
            .set_plugins(install_with_clock(&event_loop, directory.path(), |state| state, clock).unwrap());
        (directory, display, compositor, event_loop, client)
    }

    pub(super) fn pump_until(
        event_loop: &mut EventLoop<'static, Compositor>,
        display: &mut Display<Compositor>,
        compositor: &mut Compositor,
        condition: impl Fn(&Compositor) -> bool,
    ) {
        let started = Instant::now();
        while !condition(compositor) {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "timed out waiting for actions"
            );
            compositor.advance_time();
            event_loop.dispatch(Duration::from_millis(2), compositor).unwrap();
            let _dispatched = display.dispatch_clients(compositor).unwrap();
            display.flush_clients().unwrap();
        }
    }

    pub(super) fn plugin_script(gate: &str, notices: &[serde_json::Value]) -> String {
        let lines: String = notices
            .iter()
            .map(|actions| {
                serde_json::to_string(&serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "actions",
                    "params": { "actions": actions },
                }))
                .unwrap()
            })
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            r#"#!/usr/bin/env python3
import json, sys
from pathlib import Path
root = Path(__file__).parent
for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        print(json.dumps({{"jsonrpc":"2.0","id":msg["id"],"result":{{"protocol_version":0,"encoding":"json","events":["focus"]}}}}), flush=True)
        with (root / {gate:?}).open("rb", buffering=0) as g:
            g.read(1)
        sys.stdout.write({lines:?} + "\n")
        sys.stdout.flush()
"#
        )
    }

    pub(super) fn run_ready(
        plugins: &[(&str, &str)],
        fifos: &[&str],
    ) -> (
        tempfile::TempDir,
        Display<Compositor>,
        Compositor,
        EventLoop<'static, Compositor>,
        InputClient,
    ) {
        let (directory, mut display, mut compositor, mut event_loop, client) = setup(plugins, fifos);
        let expected = plugins.len();
        pump_until(&mut event_loop, &mut display, &mut compositor, |compositor| {
            compositor.initialized_plugins() == expected
        });
        (directory, display, compositor, event_loop, client)
    }

    pub(super) const fn key_a() -> u32 {
        KEY_A
    }

    pub(super) const fn key_b() -> u32 {
        KEY_B
    }

    pub(super) const fn min_gap() -> Duration {
        MIN_GAP
    }
}

#[test]
fn a_notice_inside_the_key_text_gap_applies_after_the_delayed_rest() {
    use key_text_gap::{Seen, key_a, key_b, min_gap, plugin_script, pump_until, run_ready};
    let script = plugin_script(
        "gate",
        &[
            serde_json::json!([
                { "type": "key", "key": "a" },
                { "type": "text", "text": "first" }
            ]),
            serde_json::json!([
                { "type": "key", "key": "b" }
            ]),
        ],
    );
    let (directory, mut display, mut compositor, mut event_loop, client) =
        run_ready(&[("plugin", &script)], &["gate"]);
    fs::write(directory.path().join("gate"), b"x").unwrap();
    pump_until(&mut event_loop, &mut display, &mut compositor, |_| {
        client.seen().len() >= 3
    });
    let seen = client.seen();
    client.finish();
    let kinds: Vec<Seen> = seen.iter().map(|(_, event)| event.clone()).collect();
    assert_eq!(
        kinds,
        vec![Seen::Key(key_a()), Seen::Text("first".into()), Seen::Key(key_b())]
    );
    assert!(
        seen[1].0.duration_since(seen[0].0) >= min_gap(),
        "first text did not wait for the gap: {seen:?}"
    );
}

#[test]
fn notices_from_another_plugin_do_not_wait_for_the_gap() {
    use key_text_gap::{Seen, key_a, key_b, min_gap, plugin_script, pump_until, run_ready};
    let first = plugin_script(
        "gate_a",
        &[serde_json::json!([
            { "type": "key", "key": "a" },
            { "type": "text", "text": "first" }
        ])],
    );
    let second = plugin_script(
        "gate_b",
        &[serde_json::json!([
            { "type": "key", "key": "b" }
        ])],
    );
    let (directory, mut display, mut compositor, mut event_loop, client) =
        run_ready(&[("first", &first), ("second", &second)], &["gate_a", "gate_b"]);
    fs::write(directory.path().join("gate_a"), b"x").unwrap();
    pump_until(&mut event_loop, &mut display, &mut compositor, |_| {
        !client.seen().is_empty()
    });
    fs::write(directory.path().join("gate_b"), b"x").unwrap();
    pump_until(&mut event_loop, &mut display, &mut compositor, |_| {
        client.seen().len() >= 3
    });
    let seen = client.seen();
    client.finish();
    let kinds: Vec<Seen> = seen.iter().map(|(_, event)| event.clone()).collect();
    assert_eq!(
        kinds,
        vec![Seen::Key(key_a()), Seen::Key(key_b()), Seen::Text("first".into())]
    );
    assert!(
        seen[2].0.duration_since(seen[0].0) >= min_gap(),
        "first plugin's rest did not wait for the gap: {seen:?}"
    );
}

#[test]
fn a_queued_notice_with_its_own_key_and_text_waits_its_own_gap() {
    use key_text_gap::{Seen, key_a, key_b, min_gap, plugin_script, pump_until, run_ready};
    let script = plugin_script(
        "gate",
        &[
            serde_json::json!([
                { "type": "key", "key": "a" },
                { "type": "text", "text": "first" }
            ]),
            serde_json::json!([
                { "type": "key", "key": "b" },
                { "type": "text", "text": "second" }
            ]),
        ],
    );
    let (directory, mut display, mut compositor, mut event_loop, client) =
        run_ready(&[("plugin", &script)], &["gate"]);
    fs::write(directory.path().join("gate"), b"x").unwrap();
    pump_until(&mut event_loop, &mut display, &mut compositor, |_| {
        client.seen().len() >= 4
    });
    let seen = client.seen();
    client.finish();
    let kinds: Vec<Seen> = seen.iter().map(|(_, event)| event.clone()).collect();
    assert_eq!(
        kinds,
        vec![
            Seen::Key(key_a()),
            Seen::Text("first".into()),
            Seen::Key(key_b()),
            Seen::Text("second".into()),
        ]
    );
    assert!(
        seen[1].0.duration_since(seen[0].0) >= min_gap(),
        "first notice did not wait for its gap: {seen:?}"
    );
    assert!(
        seen[3].0.duration_since(seen[2].0) >= min_gap(),
        "queued notice did not wait its own gap: {seen:?}"
    );
}

#[test]
fn dropping_the_event_loop_frees_the_plugin_reader() {
    let event_loop = smithay::reexports::calloop::EventLoop::try_new().unwrap();
    let reader = tehuti::plugins::insert_test_reader(&event_loop).unwrap();
    assert!(reader.session_alive());
    drop(event_loop);
    assert!(
        !reader.session_alive(),
        "event loop still holds the plugin reader session"
    );
}

#[test]
fn a_plugin_that_queues_too_many_notices_is_stopped_with_its_queue() {
    use key_text_gap::{Seen, plugin_script, pump_until, run_ready};
    let notice = serde_json::json!([
        { "type": "key", "key": "a" },
        { "type": "text", "text": "again" }
    ]);
    let script = plugin_script("gate", &vec![notice; 200]);
    let (directory, mut display, mut compositor, mut event_loop, client) =
        run_ready(&[("plugin", &script)], &["gate"]);
    fs::write(directory.path().join("gate"), b"x").unwrap();
    pump_until(&mut event_loop, &mut display, &mut compositor, |compositor| {
        compositor.initialized_plugins() == 0
    });
    let stopped = Instant::now();
    pump_until(&mut event_loop, &mut display, &mut compositor, |_| {
        stopped.elapsed() > Duration::from_millis(300)
    });
    let texts = client
        .seen()
        .iter()
        .filter(|(_, event)| matches!(event, Seen::Text(_)))
        .count();
    client.finish();
    assert!(texts < 3, "the stopped plugin typed {texts} more times");
}

#[test]
fn the_delayed_text_of_a_plugin_that_exits_still_applies() {
    use key_text_gap::{Seen, key_a, plugin_script, pump_until, run_ready};
    let script = plugin_script(
        "gate",
        &[serde_json::json!([
            { "type": "key", "key": "a" },
            { "type": "text", "text": "last" }
        ])],
    ) + "        sys.exit()\n";
    let (directory, mut display, mut compositor, mut event_loop, client) =
        run_ready(&[("plugin", &script)], &["gate"]);
    fs::write(directory.path().join("gate"), b"x").unwrap();
    pump_until(&mut event_loop, &mut display, &mut compositor, |_| {
        client.seen().len() >= 2
    });
    let kinds: Vec<Seen> = client.seen().into_iter().map(|(_, event)| event).collect();
    client.finish();
    assert_eq!(kinds, [Seen::Key(key_a()), Seen::Text("last".into())]);
}
