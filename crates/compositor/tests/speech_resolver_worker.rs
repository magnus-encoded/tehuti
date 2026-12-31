//! The speech resolver runs off the compositor loop, and its real curl path holds up.

#![cfg(test)]

mod tests {
    use core::{cell::Cell, time::Duration};
    use std::rc::Rc;
    use std::{
        io,
        os::unix::fs::PermissionsExt as _,
        path::{Path, PathBuf},
        time::Instant,
    };

    use proptest::prelude::*;
    use smithay::reexports::{
        calloop::{self, EventLoop},
        wayland_server::Display,
    };
    use tehuti::{
        display_mode_store::Store,
        speech::{
            resolver::{ApiKey, Curl, DEADLINE, OptIn, Resolver, Transport, TurnLog},
            resolver_worker::{HELD_LIMIT, Job, Link, Pending, Reply, Waiting, Worker},
        },
        state::Compositor,
    };
    use tehuti_protocol::Event;

    const REPLY: &str = r#"{"answers":{"command":{"choice":"mute","confidence":0.95,"probabilities":{"mute":0.95,"pause":0.05}}}}"#;

    /// Sleeps `delay_for` the transcript's first word before answering.
    struct Slow {
        delays: Vec<(&'static str, Duration)>,
    }

    impl Transport for Slow {
        fn post(&self, _key: &ApiKey, body: &str, _deadline: Duration) -> io::Result<String> {
            let value: serde_json::Value = serde_json::from_str(body).map_err(io::Error::other)?;
            let transcript = value["state"]["transcript"]
                .as_str()
                .ok_or_else(|| io::Error::other("no transcript"))?
                .to_owned();
            assert!(!transcript.starts_with("explode"), "the model client panicked");
            if let Some((_, delay)) = self.delays.iter().find(|(word, _)| transcript.starts_with(word)) {
                std::thread::sleep(*delay);
            }
            Ok(REPLY.into())
        }
    }

    fn key() -> Option<ApiKey> {
        ApiKey::new("secret-key-123".into())
    }

    fn worker_into(delays: Vec<(&'static str, Duration)>) -> (Worker, calloop::channel::Channel<Reply>) {
        let (sender, receiver) = calloop::channel::channel();
        let worker = Worker::spawn(Resolver::new(Slow { delays }, key()), move |reply| {
            sender.send(reply).is_ok()
        })
        .unwrap();
        (worker, receiver)
    }

    #[test]
    fn a_slow_resolver_never_blocks_the_loop() {
        let (worker, receiver) = worker_into(vec![("slow", Duration::from_millis(400))]);
        let mut event_loop: EventLoop<Vec<Reply>> = EventLoop::try_new().unwrap();
        let _token = event_loop
            .handle()
            .insert_source(receiver, |event, (), replies| {
                if let calloop::channel::Event::Msg(reply) = event {
                    replies.push(reply);
                }
            })
            .unwrap();
        let started = Instant::now();
        assert!(worker.submit(Job {
            number: 1,
            transcript: "slow words".into(),
            commands: vec!["mute".into(), "pause".into()],
        }));
        assert!(
            started.elapsed() < Duration::from_millis(250),
            "submit waited for the model"
        );
        let mut replies = Vec::new();
        let mut turns = 0_u32;
        while replies.is_empty() && started.elapsed() < Duration::from_secs(5) {
            event_loop
                .dispatch(Duration::from_millis(5), &mut replies)
                .unwrap();
            turns += 1;
        }
        assert_eq!(replies.len(), 1, "the reply arrived through the loop");
        assert!(
            turns >= 20,
            "the loop kept dispatching while the model slept, ran {turns} turns"
        );
        assert!(replies[0].answer.is_some());
    }

    proptest! {
        #[test]
        fn only_the_newest_utterance_takes_its_reply(count in 1_usize..8, order in any::<u64>()) {
            let mut pending = Pending::default();
            let ids: Vec<u64> = (0..count)
                .map(|index| pending.begin(Waiting { transcript: format!("t{index}"), target: None, commands: Vec::new() }).0)
                .collect();
            let mut shuffled = ids.clone();
            let length = shuffled.len();
            shuffled.rotate_left(usize::try_from(order).unwrap_or(0).checked_rem(length).unwrap_or(0));
            let taken: Vec<u64> = shuffled.into_iter().filter(|number| pending.finish(*number).is_some()).collect();
            prop_assert_eq!(taken, vec![*ids.last().unwrap()]);
            prop_assert!(!pending.is_waiting());
        }
    }

    #[expect(
        clippy::redundant_pub_crate,
        reason = "test helpers also satisfy unreachable_pub"
    )]
    pub(super) fn lines(path: &Path) -> Vec<serde_json::Value> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn editor_compositor(directory: &Path) -> (Display<Compositor>, Compositor) {
        let contexts = directory.join("contexts");
        std::fs::create_dir_all(contexts.join("editor")).unwrap();
        std::fs::write(
            contexts.join("editor/context.toml"),
            "app_id = 'editor'\nunmatched_speech = 'type'\n[buttons]\n[speech]\n'mute' = { notify = 'muted' }\n'pause' = { notify = 'paused' }\n",
        )
        .unwrap();
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_contexts(tehuti::contexts::load(&contexts));
        compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        (display, compositor)
    }

    #[expect(
        clippy::redundant_pub_crate,
        reason = "test helpers also satisfy unreachable_pub"
    )]
    pub(super) struct Rig {
        _display: Display<Compositor>,
        pub(super) compositor: Compositor,
        event_loop: EventLoop<'static, Compositor>,
        pub(super) log_path: PathBuf,
        arrived: Rc<Cell<usize>>,
        directory: tempfile::TempDir,
    }

    #[expect(
        clippy::redundant_pub_crate,
        reason = "test helpers also satisfy unreachable_pub"
    )]
    pub(super) fn rig(delays: Vec<(&'static str, Duration)>) -> Rig {
        let directory = tempfile::tempdir().unwrap();
        let (display, mut compositor) = editor_compositor(directory.path());
        let opt_in = OptIn::stored_at(Store::new(directory.path().join("opt-in")));
        opt_in.set(true).unwrap();
        let log_path = directory.path().join("turns.jsonl");
        let (worker, receiver) = worker_into(delays);
        compositor.set_speech_resolver(Link::new(
            worker,
            opt_in,
            Some(TurnLog::stored_at(log_path.clone())),
        ));
        let event_loop: EventLoop<Compositor> = EventLoop::try_new().unwrap();
        let arrived = Rc::new(Cell::new(0_usize));
        let counter = Rc::clone(&arrived);
        let _token = event_loop
            .handle()
            .insert_source(receiver, move |event, (), target| {
                if let calloop::channel::Event::Msg(reply) = event {
                    counter.set(counter.get().saturating_add(1));
                    target.resolver_replied(&reply);
                }
            })
            .unwrap();
        Rig {
            _display: display,
            compositor,
            event_loop,
            log_path,
            arrived,
            directory,
        }
    }

    impl Rig {
        pub(super) fn say(&mut self, text: &str) {
            self.compositor.handle(&Event::Speech {
                text: tehuti_protocol::Text::new(text.into()).unwrap(),
            });
        }

        fn pump_for(&mut self, span: Duration) {
            let started = Instant::now();
            while started.elapsed() < span {
                self.event_loop
                    .dispatch(Duration::from_millis(5), &mut self.compositor)
                    .unwrap();
            }
        }
    }

    #[test]
    fn spoken_launcher_requests_bypass_the_resolver() {
        let mut rig = rig(Vec::new());
        std::fs::write(
            rig.directory.path().join("destinations.toml"),
            r#"
[[destinations]]
name = "Quasar"
[[destinations.routes]]
steps = [{ icon = "book", target = { kind = "action", value = { type = "notice", text = "Route reached" } } }]
"#,
        )
        .unwrap();
        rig.compositor
            .configure_destinations(tehuti::destinations::Paths {
                config: rig.directory.path().into(),
                projects: rig.directory.path().join("projects"),
                data: Vec::new(),
            });
        rig.compositor
            .say(tehuti_protocol::Text::new("Open Quasar.".into()).unwrap());
        assert!(
            !rig.compositor.speech_resolver_waiting(),
            "the launcher owns the transcript before the resolver"
        );
        let list = rig.compositor.choice_list().expect("speech opens the launcher");
        assert_eq!(
            list.candidates().first().map(|row| row.candidate.name.as_str()),
            Some("Quasar")
        );
        assert_ne!(
            rig.compositor.visible_notice_text().as_deref(),
            Some("UNKNOWN SPOKEN KEY")
        );
        rig.compositor.handle(&Event::Button {
            name: tehuti_protocol::ButtonName::South,
            state: tehuti_protocol::ButtonState::Pressed,
        });
        assert_eq!(
            rig.compositor.visible_notice_text().as_deref(),
            Some("Route reached")
        );
    }

    #[test]
    fn zoom_bypasses_the_speech_resolver() {
        let mut rig = rig(Vec::new());
        let with_zoom = tehuti_protocol::parse_context(
            "app_id = 'editor'\nunmatched_speech = 'type'\n[zoom]\nin = { key = 'equal', mods = ['ctrl'] }\n[buttons]\n[speech]\n'mute' = { notify = 'muted' }\n'pause' = { notify = 'paused' }\n",
        )
        .unwrap();
        rig.compositor.set_contexts(vec![with_zoom]);
        rig.compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        rig.say("zoom");
        assert!(
            !rig.compositor.speech_resolver_waiting(),
            "saying zoom must bypass the speech resolver"
        );
        assert!(
            rig.compositor
                .adjuster()
                .is_some_and(tehuti_core::adjuster::Gauge::is_zoom),
            "saying zoom must open the zoom adjuster immediately"
        );
        rig.compositor.handle(&Event::Button {
            name: tehuti_protocol::ButtonName::East,
            state: tehuti_protocol::ButtonState::Pressed,
        });
        rig.compositor.handle(&Event::Button {
            name: tehuti_protocol::ButtonName::East,
            state: tehuti_protocol::ButtonState::Released,
        });
        rig.compositor
            .say(tehuti_protocol::Text::new("zoom".into()).unwrap());
        assert!(
            !rig.compositor.speech_resolver_waiting(),
            "picking zoom through say must bypass the speech resolver"
        );
        assert!(
            rig.compositor
                .adjuster()
                .is_some_and(tehuti_core::adjuster::Gauge::is_zoom),
            "picking zoom through say must open the zoom adjuster immediately"
        );
        assert!(
            lines(&rig.log_path).is_empty(),
            "zoom must not be recorded as a resolver turn"
        );
    }

    fn speech_outcomes(path: &Path) -> Vec<tehuti::modality_log::SpeechOutcome> {
        use tehuti::modality_log::{Line, Record};
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(|line| match serde_json::from_str::<Line>(line).unwrap().record {
                Record::Speech { outcome, .. } => Some(outcome),
                Record::SessionStart
                | Record::SessionEnd
                | Record::Input { .. }
                | Record::Fallback { .. }
                | Record::GuideChord { .. }
                | Record::LevelChanged { .. }
                | Record::SurfaceOpened { .. } => None,
            })
            .collect()
    }

    fn start_both_logs(rig: &mut Rig) -> (PathBuf, PathBuf) {
        use tehuti::modality_log::{FileSink, Recorder, Stamp};

        let speech_path = rig.directory.path().join("speech.jsonl");
        let switch = rig.directory.path().join("modality-log");
        std::fs::write(&switch, "on\n").unwrap();
        rig.compositor
            .load_speech_log(&Store::new(switch), speech_path.clone(), 7);
        let modality_path = rig.directory.path().join("modality.jsonl");
        rig.compositor.set_modality_log(Recorder::start(
            FileSink::open(modality_path.clone(), FileSink::DEFAULT_CAP_BYTES).unwrap(),
            Stamp {
                elapsed: rig.compositor.start_time.elapsed(),
                unix_ms: 1,
            },
        ));
        (speech_path, modality_path)
    }

    fn say_as_a_take(compositor: &mut Compositor, words: &str) {
        use tehuti_core::speech::SpeechInput;

        for input in [SpeechInput::Available, SpeechInput::Press, SpeechInput::Release] {
            if input == SpeechInput::Release {
                compositor.handle(&Event::Tick {
                    elapsed: Duration::from_millis(300),
                });
            }
            compositor.speech_input(input);
        }
        compositor.speech_input(SpeechInput::Transcript {
            session: 0,
            text: tehuti_protocol::Text::new(words.into()).unwrap(),
        });
    }

    #[test]
    fn a_take_the_resolver_holds_gives_one_line_in_each_log() {
        use tehuti::{
            modality_log::SpeechOutcome,
            speech_log::{Line, Outcome, Record},
        };

        let mut rig = rig(Vec::new());
        let (speech_path, modality_path) = start_both_logs(&mut rig);
        say_as_a_take(&mut rig.compositor, "zebra quartz umbrella");
        assert!(rig.compositor.speech_resolver_waiting());
        for _ in 0..5 {
            rig.compositor.handle(&Event::Tick {
                elapsed: Duration::from_millis(5),
            });
        }
        assert_eq!(
            lines(&speech_path).len(),
            0,
            "the take stays open while the model thinks"
        );
        let mut turns = 0_u32;
        while rig.compositor.speech_resolver_waiting() {
            turns += 1;
            assert!(turns < 200, "the model never answered");
            rig.pump_for(Duration::from_millis(25));
        }
        rig.compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(5),
        });
        drop(rig.compositor.end_modality_log());
        assert_eq!(speech_outcomes(&modality_path), vec![SpeechOutcome::Matched]);
        let takes: Vec<Outcome> = lines(&speech_path)
            .iter()
            .filter_map(
                |line| match serde_json::from_value::<Line>(line.clone()).unwrap().record {
                    Record::Take { outcome, .. } => Some(outcome),
                    Record::Correction { .. } => None,
                },
            )
            .collect();
        assert_eq!(
            takes,
            vec![Outcome::Verb { verb: "mute".into() }],
            "the model's answer settles the original take once"
        );
    }

    #[test]
    fn tool_words_bypass_the_speech_resolver() {
        use tehuti::modality_log::{FileSink, Recorder, SpeechOutcome, Stamp};
        use tehuti_core::speech::SpeechInput;

        let mut keyboard_rig = rig(Vec::new());
        let log_path = keyboard_rig.directory.path().join("modality.jsonl");
        keyboard_rig.compositor.set_modality_log(Recorder::start(
            FileSink::open(log_path.clone(), FileSink::DEFAULT_CAP_BYTES).unwrap(),
            Stamp {
                elapsed: keyboard_rig.compositor.start_time.elapsed(),
                unix_ms: 1,
            },
        ));
        for input in [SpeechInput::Available, SpeechInput::Press, SpeechInput::Release] {
            if input == SpeechInput::Release {
                keyboard_rig.compositor.handle(&Event::Tick {
                    elapsed: Duration::from_millis(300),
                });
            }
            keyboard_rig.compositor.speech_input(input);
        }
        keyboard_rig.compositor.speech_input(SpeechInput::Transcript {
            session: 0,
            text: tehuti_protocol::Text::new("keyboard".into()).unwrap(),
        });
        assert!(!keyboard_rig.compositor.speech_resolver_waiting());
        assert!(keyboard_rig.compositor.on_screen_keyboard().is_open());
        assert_eq!(lines(&keyboard_rig.log_path), Vec::<serde_json::Value>::new());
        drop(keyboard_rig.compositor.end_modality_log());
        assert_eq!(speech_outcomes(&log_path), vec![SpeechOutcome::Matched]);

        let mut mouse_rig = rig(Vec::new());
        assert_eq!(mouse_rig.compositor.cursor_location(), None);
        mouse_rig
            .compositor
            .say(tehuti_protocol::Text::new("mouse mode".into()).unwrap());
        assert!(!mouse_rig.compositor.speech_resolver_waiting());
        assert!(mouse_rig.compositor.cursor_location().is_some());
        assert_eq!(lines(&mouse_rig.log_path), Vec::<serde_json::Value>::new());

        mouse_rig.say("zebra quartz umbrella");
        assert!(mouse_rig.compositor.speech_resolver_waiting());
    }

    #[test]
    fn a_late_reply_for_a_superseded_utterance_is_dropped() {
        let mut rig = rig(vec![("first", Duration::from_millis(400))]);
        let started = Instant::now();
        rig.say("first unknown words");
        assert!(rig.compositor.speech_resolver_waiting());
        rig.say("second unknown words");
        assert!(
            started.elapsed() < Duration::from_millis(400),
            "handling waited for the model"
        );
        rig.pump_for(Duration::from_millis(900));
        assert_eq!(rig.arrived.get(), 2, "the superseded reply did arrive, late");
        let turns = lines(&rig.log_path);
        assert_eq!(turns.len(), 2, "the late reply adds no line: {turns:?}");
        assert_eq!(turns[0]["heard"], "first unknown words");
        assert_eq!(
            turns[0]["outcome"], "dictated",
            "the superseded utterance dictates in order"
        );
        assert_eq!(turns[1]["heard"], "second unknown words");
        assert_eq!(turns[1]["outcome"], "ran");
        assert_eq!(turns[1]["chosen"]["command"], "mute");
    }

    #[test]
    fn a_later_matched_phrase_or_focus_change_settles_the_held_utterance_first() {
        let mut rig = rig(vec![("first", Duration::from_millis(300))]);
        rig.say("first unknown words");
        assert!(rig.compositor.speech_resolver_waiting());
        rig.say("pause");
        assert!(
            !rig.compositor.speech_resolver_waiting(),
            "the held utterance dictated before the next phrase"
        );
        rig.say("first again");
        rig.compositor.handle(&Event::Focus {
            app_id: Some("other".into()),
            title: String::new(),
        });
        assert!(
            !rig.compositor.speech_resolver_waiting(),
            "focus never moves a held utterance to another window"
        );
        rig.pump_for(Duration::from_millis(700));
        let turns = lines(&rig.log_path);
        let heard: Vec<_> = turns
            .iter()
            .map(|turn| turn["heard"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(heard, ["first unknown words", "first again"]);
        assert!(turns.iter().all(|turn| turn["outcome"] == "dictated"));
    }

    #[test]
    fn saving_a_destination_settles_the_held_utterance_first() {
        let mut rig = rig(vec![("first", Duration::from_millis(300))]);
        rig.compositor
            .configure_destinations(tehuti::destinations::Paths {
                config: rig.directory.path().into(),
                projects: rig.directory.path().join("projects"),
                data: Vec::new(),
            });
        rig.say("first unknown words");
        assert!(rig.compositor.speech_resolver_waiting());
        rig.say("save this as notes");
        assert!(!rig.compositor.speech_resolver_waiting());
        let turns = lines(&rig.log_path);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0]["heard"], "first unknown words");
        assert_eq!(turns[0]["outcome"], "dictated");
    }

    #[test]
    fn a_button_press_or_a_typed_phrase_sees_the_dictation_first() {
        let mut rig = rig(vec![("first", Duration::from_millis(300))]);
        rig.say("first unknown words");
        assert!(rig.compositor.speech_resolver_waiting());
        rig.compositor.handle(&Event::Button {
            name: tehuti_protocol::ButtonName::South,
            state: tehuti_protocol::ButtonState::Pressed,
        });
        assert!(
            !rig.compositor.speech_resolver_waiting(),
            "a button press settled the held utterance"
        );
        rig.say("first once more");
        assert!(rig.compositor.speech_resolver_waiting());
        rig.compositor
            .say(tehuti_protocol::Text::new("pause".into()).unwrap());
        assert!(
            !rig.compositor.speech_resolver_waiting(),
            "a typed phrase settled it"
        );
        let heard: Vec<_> = lines(&rig.log_path)
            .iter()
            .map(|turn| {
                (
                    turn["heard"].as_str().unwrap().to_owned(),
                    turn["outcome"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(
            heard,
            [
                ("first unknown words".to_owned(), "dictated".to_owned()),
                ("first once more".to_owned(), "dictated".to_owned())
            ]
        );
    }

    #[test]
    fn a_retitle_of_the_same_application_dictates_the_held_utterance() {
        let mut rig = rig(vec![("first", Duration::from_millis(300))]);
        rig.say("first unknown words");
        assert!(rig.compositor.speech_resolver_waiting());
        rig.compositor
            .focused_title_changed(Some("editor".into()), "new title".into());
        assert!(!rig.compositor.speech_resolver_waiting());
        let turns = lines(&rig.log_path);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0]["outcome"], "dictated");
    }

    #[test]
    fn a_resolver_that_never_answers_dictates_after_the_limit() {
        let mut rig = rig(vec![("hang", Duration::from_secs(30))]);
        rig.say("hang forever");
        let held_at = Instant::now();
        rig.compositor.abandon_stale_resolver(held_at, HELD_LIMIT);
        assert!(rig.compositor.speech_resolver_waiting(), "not yet stale");
        rig.compositor
            .abandon_stale_resolver(held_at + HELD_LIMIT * 2, HELD_LIMIT);
        assert!(!rig.compositor.speech_resolver_waiting());
        let turns = lines(&rig.log_path);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0]["outcome"], "dictated");
    }

    #[test]
    fn a_panicking_resolver_still_replies_and_dictates() {
        let mut rig = rig(Vec::new());
        rig.say("explode now");
        rig.pump_for(Duration::from_millis(300));
        assert!(!rig.compositor.speech_resolver_waiting());
        let turns = lines(&rig.log_path);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0]["outcome"], "dictated");
        assert_eq!(turns[0]["chosen"], serde_json::Value::Null);
    }

    #[test]
    fn nothing_is_held_without_the_opt_in() {
        let directory = tempfile::tempdir().unwrap();
        let (_display, mut compositor) = editor_compositor(directory.path());
        let (worker, _receiver) = worker_into(Vec::new());
        compositor.set_speech_resolver(Link::new(
            worker,
            OptIn::stored_at(Store::new(directory.path().join("opt-in"))),
            None,
        ));
        compositor.handle(&Event::Speech {
            text: tehuti_protocol::Text::new("unknown words".into()).unwrap(),
        });
        assert!(!compositor.speech_resolver_waiting());
    }

    fn script(directory: &Path, body: &str) -> PathBuf {
        let path = directory.join("fake-curl");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn a_missing_curl_fails_the_post_and_reports_unavailable() {
        let curl = Curl::program_at("/nonexistent/curl".into());
        assert!(!curl.available());
        let error = curl.post(&key().unwrap(), "{}", DEADLINE).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(Curl::PACKAGE, "curl");
    }

    #[test]
    fn curl_that_outlives_the_deadline_is_killed() {
        let directory = tempfile::tempdir().unwrap();
        let curl = Curl::program_at(script(directory.path(), "exec sleep 30"));
        let started = Instant::now();
        let error = curl
            .post(&key().unwrap(), "{}", Duration::from_millis(100))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the child was not killed"
        );
    }

    #[test]
    fn curl_ignores_its_rc_file_and_never_sees_the_key_in_arguments() {
        let directory = tempfile::tempdir().unwrap();
        let arguments = directory.path().join("arguments");
        let program = script(
            directory.path(),
            &format!(
                "printf '%s\\n' \"$@\" > '{}'\ncat > /dev/null\necho '{{}}'",
                arguments.display()
            ),
        );
        let reply = Curl::program_at(program)
            .post(&key().unwrap(), "{}", DEADLINE)
            .unwrap();
        assert_eq!(reply.trim(), "{}");
        let seen = std::fs::read_to_string(arguments).unwrap();
        assert_eq!(
            seen.lines().next(),
            Some("-q"),
            "-q must come first so ~/.curlrc is ignored"
        );
        assert!(!seen.contains("secret-key-123"));
    }

    #[test]
    fn a_key_that_could_break_the_config_is_refused() {
        for bad in ["a\"b", "a\\b", "a b", "", "a\nb"] {
            assert!(ApiKey::new(bad.to_owned()).is_none(), "{bad:?}");
        }
        assert!(ApiKey::new("sk-abc_123".into()).is_some());
    }
}

#[test]
fn built_in_phrases_bypass_the_speech_resolver() {
    use tehuti_protocol::{ButtonName, ButtonState, Event};

    let mut rig = tests::rig(Vec::new());
    rig.say("stack");
    assert!(
        !rig.compositor.speech_resolver_waiting(),
        "stack must bypass the speech resolver"
    );
    assert!(
        rig.compositor
            .adjuster()
            .is_some_and(tehuti_core::adjuster::Gauge::is_stack),
        "stack must open its gauge immediately"
    );
    assert_eq!(tests::lines(&rig.log_path), Vec::<serde_json::Value>::new());

    for state in [ButtonState::Pressed, ButtonState::Released] {
        rig.compositor.handle(&Event::Button {
            name: ButtonName::East,
            state,
        });
    }
    assert!(rig.compositor.adjuster().is_none());

    rig.say("zebra quartz umbrella");
    assert!(
        rig.compositor.speech_resolver_waiting(),
        "an unknown phrase must wait for the speech resolver"
    );
}
