//! Sound voice destinations, controller step chords, bar state and ADR 0008 signposts.

#[cfg(test)]
mod tests {
    use core::time::Duration;
    use proptest::prelude::*;
    use tehuti_core::{
        Level,
        bar::Tone,
        dispatch::{Effect, Input, State, step},
        launcher::Launcher,
        sound::{AudioOutput, SoundCommand, match_output, next_output},
    };
    use tehuti_protocol::{ButtonName, ButtonState, Event, Text, parse_context};

    fn run(state: State, initial: Input) -> (State, Vec<Effect>) {
        run_with_poll(state, initial, None)
    }

    #[expect(clippy::too_many_lines, reason = "exhaustive dispatch test harness")]
    fn run_with_poll(mut state: State, initial: Input, mut on_poll: Option<Input>) -> (State, Vec<Effect>) {
        let mut trace = Vec::new();
        let depth = state.busy();
        let (mut next, mut effects) = step(state, initial);
        state = next;
        loop {
            let mut reply = Input::Resume;
            for effect in effects {
                trace.push(effect.clone());
                match effect {
                    Effect::ReadClock => reply = Input::ClockRead(Duration::from_millis(16)),
                    Effect::QueryPlugin(_) => reply = Input::PluginActive(false),
                    Effect::DispatchPlugin { .. } => reply = Input::PluginRequest(None),
                    Effect::Supervise => reply = Input::Supervised(Vec::new()),
                    Effect::ConfirmSecret(_) => reply = Input::SecretConfirmation(false),
                    Effect::SpeechCommand(_) => reply = Input::SpeechSent(true),
                    Effect::PollSpeech(_) => reply = Input::SpeechPolled(Vec::new()),
                    Effect::PollSources => {
                        if let Some(injected) = on_poll.take() {
                            let (updated, _) = step(state, injected);
                            state = updated;
                        }
                    }
                    Effect::Handle(event) => {
                        let (handled, mut nested) = run(
                            state,
                            Input::Event {
                                event,
                                elapsed: Duration::ZERO,
                            },
                        );
                        state = handled;
                        trace.append(&mut nested);
                    }
                    Effect::ChooseLauncher(_)
                    | Effect::LauncherUsed(_)
                    | Effect::OpenLauncher(_)
                    | Effect::ConfigureCurrentContext { .. }
                    | Effect::AdjusterValue { .. }
                    | Effect::ReadVolume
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
                    | Effect::RetrySpeech
                    | Effect::PasswordSpeechIgnored
                    | Effect::RunMenuCommand(_)
                    | Effect::SettingsMode(_)
                    | Effect::PersistMode(_)
                    | Effect::SettingsScale(_)
                    | Effect::SettingsBarFont(_)
                    | Effect::SettingsBarCorner(_)
                    | Effect::SetUpdateChannel(_)
                    | Effect::SettingsModalityLog(_)
                    | Effect::WallpaperPreview(_)
                    | Effect::WallpaperSave(_)
                    | Effect::UnlockWallpapers
                    | Effect::SettingsController(_)
                    | Effect::PersistController(_)
                    | Effect::PersistControllerTalk(_, _)
                    | Effect::PersistControllerDeadzone(_, _)
                    | Effect::RecentreController(_)
                    | Effect::SettingsMicrophone(_)
                    | Effect::SettingsSpeechEngine(_)
                    | Effect::SettingsSpeechLocation(_)
                    | Effect::SettingsControllerEnabled { .. }
                    | Effect::SettingsMicrophoneEnabled { .. }
                    | Effect::ListMicrophones
                    | Effect::ListRemoteHosts
                    | Effect::ConnectRemoteMicrophone { .. }
                    | Effect::MovePointer { .. }
                    | Effect::Scroll { .. }
                    | Effect::Click { .. }
                    | Effect::MouseMode(_)
                    | Effect::InvalidReply
                    | Effect::Chord(_)
                    | Effect::ConfirmPressed(_)
                    | Effect::ResetSecretFocus
                    | Effect::FocusGapExpired
                    | Effect::Apply(_)
                    | Effect::PluginAction(_)
                    | Effect::PluginRejected(_)
                    | Effect::SpeechFailed { .. }
                    | Effect::TranscriptReceived { .. }
                    | Effect::ReadBrightness
                    | Effect::SetBrightness(_)
                    | Effect::ShowInfo(_)
                    | Effect::Playback(_)
                    | Effect::DismissInfo
                    | Effect::ApplyUpdate
                    | Effect::ApplyRollback
                    | Effect::RestartIntoUpdate
                    | Effect::UpdateNotice(_)
                    | Effect::Desktop(_)
                    | Effect::GuideChord { .. }
                    | Effect::SaveDestination { .. }
                    | Effect::SpeechRouted { .. } => {}
                }
            }
            if state.busy() <= depth {
                return (state, trace);
            }
            (next, effects) = step(state, reply);
            state = next;
        }
    }

    fn say(state: State, phrase: &str) -> (State, Vec<Effect>) {
        run(
            state,
            Input::Event {
                event: Event::Speech {
                    text: Text::new(phrase.into()).unwrap(),
                },
                elapsed: Duration::ZERO,
            },
        )
    }

    fn button(state: State, name: ButtonName, button_state: ButtonState) -> (State, Vec<Effect>) {
        run(
            state,
            Input::Event {
                event: Event::Button {
                    name,
                    state: button_state,
                },
                elapsed: Duration::ZERO,
            },
        )
    }

    fn output(node_id: u32, name: &str, default: bool) -> AudioOutput {
        AudioOutput {
            node_id,
            name: name.into(),
            default,
        }
    }

    fn has_chip(state: &State, text: &str, tone: Tone) -> bool {
        state
            .core()
            .bar()
            .segments()
            .iter()
            .any(|segment| segment.text == text && segment.tone == tone)
    }

    #[test]
    fn spoken_sound_words_emit_destinations_and_reject_step_phrases() {
        let cases = [
            ("Mute.", Effect::SetMute(true)),
            ("Unmute!", Effect::SetMute(false)),
            ("Microphone mute.", Effect::SetMicrophoneMute(true)),
            ("Microphone on!", Effect::SetMicrophoneMute(false)),
            (
                "Speaker headphones.",
                Effect::SelectAudioOutput("headphones".into()),
            ),
        ];
        for (phrase, expected) in cases {
            let (_state, effects) = say(State::default(), phrase);
            assert!(
                effects.contains(&expected),
                "{phrase} must emit {expected:?}: {effects:?}"
            );
            assert!(
                !effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::QueryPlugin(Event::Speech { .. }))),
                "contexts and plugins must never shadow {phrase}"
            );
            assert!(
                effects.iter().any(|effect| matches!(
                    effect,
                    Effect::SpeechRouted {
                        outcome: tehuti_core::SpeechOutcome::Ran(_),
                        ..
                    }
                )),
                "{phrase} settles as a command that ran: {effects:?}"
            );
        }
        assert_eq!(
            SoundCommand::parse("next speaker"),
            None,
            "steps never go on voice (ADR 0008)"
        );
        assert_eq!(
            SoundCommand::parse("speaker"),
            Some(SoundCommand::ChooseOutput),
            "speaker opens the named output choice"
        );
    }

    #[test]
    fn guide_bumpers_and_stick_clicks_do_not_change_sound() {
        for chord_button in [
            ButtonName::LeftBumper,
            ButtonName::RightBumper,
            ButtonName::LeftStick,
            ButtonName::RightStick,
        ] {
            let (state, _) = button(State::default(), ButtonName::Guide, ButtonState::Pressed);
            let (state, mut effects) = button(state, chord_button, ButtonState::Pressed);
            let (state, button_released) = button(state, chord_button, ButtonState::Released);
            effects.extend(button_released);
            let (_, guide_released) = button(state, ButtonName::Guide, ButtonState::Released);
            effects.extend(guide_released);
            assert!(
                !effects.iter().any(|effect| matches!(
                    effect,
                    Effect::ToggleMute | Effect::ToggleMicrophoneMute | Effect::ListAudioOutputs
                )),
                "Guide + {chord_button:?} must leave sound unchanged: {effects:?}"
            );
        }
    }

    #[test]
    fn guide_chords_toggle_mute_microphone_mute_and_offer_outputs() {
        let cases = [
            (ButtonName::West, Effect::ToggleMute),
            (ButtonName::North, Effect::ToggleMicrophoneMute),
            (ButtonName::East, Effect::ListAudioOutputs),
        ];
        for (chord_button, expected) in cases {
            let (state, _) = button(State::default(), ButtonName::Guide, ButtonState::Pressed);
            let (state, effects) = button(state, chord_button, ButtonState::Pressed);
            assert!(
                effects.contains(&expected),
                "Guide + {chord_button:?} must emit {expected:?}: {effects:?}"
            );
            let (state, repeat_effects) = button(state, chord_button, ButtonState::Pressed);
            assert!(
                !repeat_effects.contains(&expected),
                "holding {chord_button:?} must not fire repeatedly"
            );
            let (state, _) = button(state, ButtonName::Guide, ButtonState::Released);
            assert_eq!(
                state.core().level(),
                Level::App,
                "a sound chord must cancel the Guide level tap"
            );
            assert!(
                state.core().menu().is_none(),
                "a sound chord must cancel the Guide menu"
            );
            let (_state, release_effects) = button(state, chord_button, ButtonState::Released);
            assert!(
                !release_effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::Apply(_))),
                "chord button release after Guide must never reach the app"
            );
        }
    }

    #[test]
    fn east_closes_an_open_system_menu_instead_of_cycling_outputs() {
        let (state, _) = button(State::default(), ButtonName::Guide, ButtonState::Pressed);
        let (state, _) = run(
            state,
            Input::Event {
                event: Event::Tick {
                    elapsed: Duration::from_millis(500),
                },
                elapsed: Duration::ZERO,
            },
        );
        assert!(state.core().menu().is_some(), "holding Guide opens system menu");
        let (state, effects) = button(state, ButtonName::East, ButtonState::Pressed);
        assert!(state.core().menu().is_none(), "East closes the open system menu");
        assert!(
            !effects.contains(&Effect::ListAudioOutputs),
            "East must not cycle outputs while the system menu is open"
        );
    }

    #[test]
    fn reentrant_sound_reply_during_poll_sources_never_drops_a_button_event() {
        let context = parse_context("app_id = 'test'\n[buttons.left_stick]\ntext = 'ok'\n").unwrap();
        let state = State::new(tehuti_core::State::with_contexts(vec![context]));
        let (state, _) = run(
            state,
            Input::Event {
                event: Event::Focus {
                    app_id: Some("test".into()),
                    title: String::new(),
                },
                elapsed: Duration::ZERO,
            },
        );
        let (_state, effects) = run_with_poll(
            state,
            Input::Event {
                event: Event::Button {
                    name: ButtonName::LeftStick,
                    state: ButtonState::Pressed,
                },
                elapsed: Duration::ZERO,
            },
            Some(Input::MicrophoneMuted(None)),
        );
        assert!(
            !effects.contains(&Effect::InvalidReply),
            "reentrant sound reply must not corrupt the outer frame"
        );
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::Apply(tehuti_protocol::Action::Text { .. }))),
            "LeftStick text action must still fire after reentrant reply: {effects:?}"
        );
    }

    #[test]
    fn sound_words_and_chords_work_in_passthrough_and_over_invitation() {
        let context = parse_context(
            "app_id = 'org.example.Game'\nbuttons = {}\n[pad]\npassthrough = true\n[speech]\n'mute' = { key = 'm' }",
        )
        .unwrap();
        let state = State::new(tehuti_core::State::with_contexts(vec![context]));
        let (state, _) = run(
            state,
            Input::Event {
                event: Event::Focus {
                    app_id: Some("org.example.Game".into()),
                    title: String::new(),
                },
                elapsed: Duration::ZERO,
            },
        );
        let (state, voice_effects) = say(state, "mute");
        assert!(
            voice_effects.contains(&Effect::SetMute(true)),
            "built-in mute beats passthrough context mappings"
        );
        let (state, _) = button(state, ButtonName::Guide, ButtonState::Pressed);
        let (_state, chord_effects) = button(state, ButtonName::West, ButtonState::Pressed);
        assert!(
            chord_effects.contains(&Effect::ToggleMute),
            "Guide + West works in passthrough"
        );

        let (invited, _) = run(
            State::default(),
            Input::Launcher(Box::new(Launcher::invitation(None))),
        );
        let (_after, effects) = say(invited, "speaker headphones");
        assert!(
            effects.contains(&Effect::SelectAudioOutput("headphones".into())),
            "sound word runs over the empty-desktop invitation"
        );
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::OpenLauncher(_))),
            "sound word must not search the launcher"
        );
    }

    #[test]
    fn speaker_choice_keeps_the_pad_in_a_passthrough_context() {
        let context =
            parse_context("app_id = 'org.example.Player'\nbuttons = {}\n[pad]\npassthrough = true").unwrap();
        let state = State::new(tehuti_core::State::with_contexts(vec![context]));
        let (state, _) = run(
            state,
            Input::Event {
                event: Event::Focus {
                    app_id: Some("org.example.Player".into()),
                    title: String::new(),
                },
                elapsed: Duration::ZERO,
            },
        );
        let (state, effects) = say(state, "speaker");
        assert!(effects.contains(&Effect::ListAudioOutputs));
        let (state, _) = run(
            state,
            Input::AudioOutputs(Ok(vec![
                output(47, "Speakers", true),
                output(51, "Headphones", false),
            ])),
        );
        let (state, _) = button(state, ButtonName::DpadDown, ButtonState::Pressed);
        let (state, _) = button(state, ButtonName::DpadDown, ButtonState::Released);
        assert_eq!(state.choice().unwrap().selected(), Some(1));
        let (_, selected) = button(state, ButtonName::South, ButtonState::Pressed);
        assert!(selected.contains(&Effect::SelectAudioOutputId(51)));
    }

    #[test]
    fn a_named_speaker_can_be_selected_while_the_output_choice_is_open() {
        let (state, _) = say(State::default(), "speaker");
        let (state, _) = run(
            state,
            Input::AudioOutputs(Ok(vec![
                output(47, "Speakers", true),
                output(51, "Headphones", false),
            ])),
        );
        let (state, effects) = say(state, "speaker headphones");
        assert!(effects.contains(&Effect::SelectAudioOutput("headphones".into())));
        assert!(state.choice().unwrap().is_open());
        let (state, _) = run(
            state,
            Input::AudioOutputSelected(Ok(output(51, "Headphones", true))),
        );
        assert!(!state.choice().unwrap().is_open());
    }

    #[test]
    fn bar_shows_mute_microphone_mute_and_output_signposts() {
        let (state, _) = run(State::default(), Input::AudioMuted(Some(true)));
        assert!(state.core().bar().muted(), "muted state tracked on bar");
        assert!(has_chip(&state, "Mute", Tone::Error), "Mute chip on bar");

        let (state, _) = run(state, Input::AudioMuted(Some(false)));
        assert!(!state.core().bar().muted(), "unmuted state clears bar flag");
        assert!(!has_chip(&state, "Mute", Tone::Error), "Mute chip clears");
        assert!(has_chip(&state, "Unmute", Tone::Result), "Unmute signpost");

        let (state, _) = run(state, Input::MicrophoneMuted(Some(true)));
        assert!(
            has_chip(&state, "Microphone mute", Tone::Error),
            "Microphone mute chip on bar"
        );
        let (state, _) = run(state, Input::MicrophoneMuted(Some(false)));
        assert!(
            has_chip(&state, "Microphone on", Tone::Result),
            "Microphone on signpost"
        );

        let headphones = output(47, "Headphones", true);
        let (state, _) = run(state, Input::AudioOutputSelected(Ok(headphones)));
        assert!(
            has_chip(&state, "Speaker headphones", Tone::Result),
            "output switch must show the exact voice phrase"
        );
    }

    #[test]
    fn output_matching_handles_exact_word_fuzzy_and_ambiguous_names() {
        let outputs = vec![
            output(41, "Built-in Audio Analog Stereo", true),
            output(47, "USB Headphones", false),
            output(52, "HDMI Monitor", false),
        ];
        assert_eq!(
            match_output(&outputs, "usb headphones").map(|chosen| chosen.node_id),
            Some(47)
        );
        assert_eq!(
            match_output(&outputs, "headphones").map(|chosen| chosen.node_id),
            Some(47)
        );
        assert_eq!(
            match_output(&outputs, "hedphones").map(|chosen| chosen.node_id),
            Some(47)
        );
        assert_eq!(match_output(&outputs, "toaster"), None);

        let ambiguous = vec![
            output(47, "USB Headphones", true),
            output(48, "Bluetooth Headphones", false),
        ];
        assert_eq!(
            match_output(&ambiguous, "headphones"),
            None,
            "ambiguous matches must not guess"
        );
    }

    proptest! {
        /// ADR 0008: every unit's signpost parses back to that exact same unit.
        #[test]
        fn every_sound_signpost_matches_what_voice_parses(
            name in "[A-Za-z][A-Za-z0-9 ]{2,24}",
            node_id in 1_u32..1000,
        ) {
            for muted in [true, false] {
                prop_assert_eq!(
                    SoundCommand::parse(SoundCommand::mute_signpost(muted)),
                    Some(SoundCommand::SetMute(muted))
                );
                prop_assert_eq!(
                    SoundCommand::parse(SoundCommand::microphone_signpost(muted)),
                    Some(SoundCommand::SetMicrophoneMute(muted))
                );
            }
            let sink = AudioOutput {
                node_id,
                name,
                default: true,
            };
            let parsed = SoundCommand::parse(&sink.signpost());
            prop_assert_eq!(
                parsed.as_ref(),
                Some(&SoundCommand::SelectOutput(sink.spoken_name()))
            );
            if let Some(SoundCommand::SelectOutput(query)) = parsed {
                prop_assert_eq!(match_output(core::slice::from_ref(&sink), &query), Some(&sink));
            }
        }

        /// Output cycling visits every sink in order and wraps back to the start.
        #[test]
        fn cycling_outputs_visits_every_sink_and_wraps(
            count in 1_usize..8,
            start in 0_usize..8,
        ) {
            let start = start.checked_rem(count).unwrap_or(0);
            let mut outputs: Vec<AudioOutput> = (0..count)
                .map(|index| AudioOutput {
                    node_id: u32::try_from(index.saturating_add(10)).unwrap_or(10),
                    name: format!("Output {index}"),
                    default: index == start,
                })
                .collect();
            let mut visited = Vec::with_capacity(count);
            for _ in 0..count {
                let chosen = next_output(&outputs).unwrap().node_id;
                visited.push(chosen);
                for sink in &mut outputs {
                    sink.default = sink.node_id == chosen;
                }
            }
            let unique: std::collections::HashSet<u32> = visited.iter().copied().collect();
            prop_assert_eq!(unique.len(), count);
            prop_assert_eq!(visited.last().copied(), outputs.get(start).map(|sink| sink.node_id));
        }
    }
}
