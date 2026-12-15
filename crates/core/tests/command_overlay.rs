#[cfg(test)]
mod command_overlay {
    use core::time::Duration;
    use tehuti_core::{
        command_overlay::{EntryAction, GroupKind},
        dispatch::{Effect, Input, Page, State, step},
        pad::PadFamily,
        quick_info::InfoItem,
    };
    use tehuti_protocol::{Action, ButtonName, ButtonState, Event, KeyName, Modifier, Text, parse_context};

    fn query_reply(effect: &Effect) -> Option<Input> {
        if matches!(effect, Effect::ReadClock) {
            Some(Input::ClockRead(Duration::ZERO))
        } else if matches!(effect, Effect::QueryPlugin(_)) {
            Some(Input::PluginActive(false))
        } else if matches!(effect, Effect::DispatchPlugin { .. }) {
            Some(Input::PluginRequest(None))
        } else if matches!(effect, Effect::Supervise) {
            Some(Input::Supervised(Vec::new()))
        } else if matches!(effect, Effect::ConfirmSecret(_)) {
            Some(Input::SecretConfirmation(false))
        } else if matches!(effect, Effect::SpeechCommand(_)) {
            Some(Input::SpeechSent(true))
        } else if matches!(effect, Effect::PollSpeech(_)) {
            Some(Input::SpeechPolled(Vec::new()))
        } else {
            None
        }
    }

    fn send_event(state: State, event: Event) -> (State, Vec<Effect>) {
        let (mut state, mut batch) = step(
            state,
            Input::Event {
                event,
                elapsed: Duration::ZERO,
            },
        );
        let mut effects = batch.clone();
        while state.busy() > 0 {
            let reply = batch.last().and_then(query_reply).unwrap_or(Input::Resume);
            let (next, more) = step(state, reply);
            state = next;
            effects.extend(more.iter().cloned());
            batch = more;
        }
        (state, effects)
    }

    fn press(state: State, name: ButtonName) -> (State, Vec<Effect>) {
        let (state, mut effects) = send_event(
            state,
            Event::Button {
                name,
                state: ButtonState::Pressed,
            },
        );
        let (state, more) = send_event(
            state,
            Event::Button {
                name,
                state: ButtonState::Released,
            },
        );
        effects.extend(more);
        (state, effects)
    }

    fn focus(state: State, app_id: &str) -> State {
        send_event(
            state,
            Event::Focus {
                app_id: Some(app_id.into()),
                title: String::new(),
            },
        )
        .0
    }

    fn say(state: State, phrase: &str) -> State {
        send_event(
            state,
            Event::Speech {
                text: Text::new(phrase.into()).unwrap(),
            },
        )
        .0
    }

    #[test]
    fn dpad_left_and_right_step_between_groups_and_a_runs_global_entry() {
        let context =
            parse_context("app_id = 'editor'\n[buttons]\nwest = { key = 's', mods = ['ctrl'] }\n").unwrap();
        let core = tehuti_core::State::with_contexts(vec![context]);
        let (state, _) = send_event(
            State::new(core),
            Event::Focus {
                app_id: Some("editor".into()),
                title: String::new(),
            },
        );

        let (state, _) = send_event(
            state,
            Event::Speech {
                text: Text::new("What can I say?".into()).unwrap(),
            },
        );
        let overlay = state.command_overlay().unwrap();
        assert_eq!(overlay.groups()[0].kind, GroupKind::Context);
        assert_eq!(overlay.groups()[1].kind, GroupKind::Global);
        assert_eq!(overlay.selected(), Some((0, 0)));

        let (state, _) = press(state, ButtonName::DpadRight);
        assert_eq!(state.command_overlay().unwrap().selected(), Some((1, 0)));

        let (state, _) = press(state, ButtonName::DpadLeft);
        assert_eq!(state.command_overlay().unwrap().selected(), Some((0, 0)));

        let (mut state, _) = press(state, ButtonName::DpadRight);
        while state.command_overlay().is_some_and(|open| {
            open.selected_item().and_then(|item| item.voice.as_deref()) != Some("what time is it")
        }) {
            let (moved, _) = press(state, ButtonName::DpadDown);
            state = moved;
        }

        let (state, effects) = press(state, ButtonName::South);
        assert!(state.command_overlay().is_none());
        assert!(
            effects.contains(&Effect::ShowInfo(InfoItem::Time)),
            "expected ShowInfo(Time) in {effects:?}"
        );
    }

    #[test]
    fn passthrough_context_allows_opening_command_overlay_and_b_releases_pad() {
        let context = parse_context("app_id = 'game'\n[pad]\npassthrough = true\n").unwrap();
        let core = tehuti_core::State::with_contexts(vec![context]);
        let (state, _) = send_event(
            State::new(core),
            Event::Focus {
                app_id: Some("game".into()),
                title: String::new(),
            },
        );
        assert!(!state.overlay_owns_pad());

        let (state, _) = send_event(
            state,
            Event::Speech {
                text: Text::new("what can i say".into()).unwrap(),
            },
        );
        assert!(state.command_overlay().is_some());
        assert!(state.overlay_owns_pad());

        let (state, _) = press(state, ButtonName::East);
        assert!(state.command_overlay().is_none());
        assert!(!state.overlay_owns_pad());
    }

    #[test]
    fn nintendo_pad_uses_east_to_confirm_and_south_to_close() {
        let mut core = tehuti_core::State::default();
        core.set_pad_family(PadFamily::Nintendo);
        let (state, _) = send_event(
            State::new(core),
            Event::Speech {
                text: Text::new("what can I say".into()).unwrap(),
            },
        );
        assert!(state.command_overlay().is_some());

        let (state, effects) = press(state, ButtonName::South);
        assert!(state.command_overlay().is_none());
        assert!(
            !effects.iter().any(|effect| matches!(effect, Effect::Apply(_))),
            "South (Back on Nintendo) must close without running: {effects:?}"
        );
    }

    fn select_voice_entry(mut state: State, voice: &str) -> State {
        let total: usize = state
            .command_overlay()
            .unwrap()
            .groups()
            .iter()
            .map(|group| group.items.len())
            .sum();
        for _ in 0..=total {
            if state.command_overlay().is_some_and(|open| {
                open.selected_item().and_then(|item| item.voice.as_deref()) == Some(voice)
            }) {
                return state;
            }
            let (moved, _) = press(state, ButtonName::DpadDown);
            state = moved;
        }
        panic!("voice entry {voice:?} not found in command overlay");
    }

    fn passthrough_tool_survives_confirm_release(phrase: &str) -> State {
        let context = parse_context("app_id = 'editor'\n[pad]\npassthrough = true\n").unwrap();
        let state = focus(
            State::new(tehuti_core::State::with_contexts(vec![context])),
            "editor",
        );
        let state = say(state, "what can i say");
        let (state, _) = press(state, ButtonName::DpadRight);
        let state = select_voice_entry(state, phrase);
        let (state, _) = press(state, ButtonName::South);
        assert!(state.command_overlay().is_none());
        state
    }

    #[test]
    fn passthrough_overlay_keyboard_stays_open_after_a_release() {
        let state = passthrough_tool_survives_confirm_release("keyboard");
        assert!(state.keyboard().is_open());
        assert!(state.overlay_owns_pad());
    }

    #[test]
    fn passthrough_overlay_mouse_mode_stays_on_after_a_release() {
        let state = passthrough_tool_survives_confirm_release("mouse mode");
        assert!(state.overlay_owns_pad());
    }

    #[test]
    fn focused_close_phrase_shadows_builtin_and_a_runs_context_action() {
        let context =
            parse_context("app_id = 'editor'\n[speech]\nclose = { key = 'r', mods = ['ctrl'] }\n").unwrap();
        let state = focus(
            State::new(tehuti_core::State::with_contexts(vec![context])),
            "editor",
        );
        let state = say(state, "what can i say");
        let overlay = state.command_overlay().unwrap();
        let closes: Vec<_> = overlay
            .groups()
            .iter()
            .flat_map(|group| &group.items)
            .filter(|item| item.voice.as_deref() == Some("close"))
            .collect();
        assert_eq!(closes.len(), 1);
        assert!(
            overlay.groups()[0]
                .items
                .iter()
                .any(|item| item.voice.as_deref() == Some("close"))
        );
        let state = select_voice_entry(state, "close");
        let (_, effects) = press(state, ButtonName::South);
        assert!(effects.contains(&Effect::Apply(Action::Key {
            key: KeyName::R,
            mods: vec![Modifier::Ctrl]
        })));
    }

    #[test]
    fn labelled_mapped_button_runs_its_action_and_attaches_matching_speech() {
        let context = parse_context(concat!(
            "app_id = 'browser'\n",
            "[buttons]\n",
            "west = { key = 'r', mods = ['ctrl'] }\n",
            "[ticker.buttons]\n",
            "west = 'Reload'\n",
            "[speech]\n",
            "'reload' = { key = 'r', mods = ['ctrl'] }\n",
        ))
        .unwrap();
        let (state, _) = send_event(
            State::new(tehuti_core::State::with_contexts(vec![context])),
            Event::Focus {
                app_id: Some("browser".into()),
                title: String::new(),
            },
        );
        let (state, _) = send_event(
            state,
            Event::Speech {
                text: Text::new("what can i say".into()).unwrap(),
            },
        );
        let overlay = state.command_overlay().unwrap();
        let context_group = &overlay.groups()[0];
        assert_eq!(context_group.items.len(), 1);
        let item = &context_group.items[0];
        assert_eq!(item.pad_text().as_deref(), Some("X"));
        assert_eq!(item.result_text(), "Reload");
        assert_eq!(item.voice.as_deref(), Some("reload"));

        let (state, effects) = press(state, ButtonName::South);
        assert!(state.command_overlay().is_none());
        assert!(
            effects.contains(&Effect::Apply(Action::Key {
                key: KeyName::R,
                mods: vec![Modifier::Ctrl],
            })),
            "expected Ctrl+R in {effects:?}"
        );
    }

    #[test]
    fn passthrough_close_holds_pad_until_release_and_clears_held_button() {
        let game = parse_context("app_id = 'game'\n[pad]\npassthrough = true\n").unwrap();
        let editor = parse_context("app_id = 'editor'\n[buttons]\n").unwrap();
        let state = focus(
            State::new(tehuti_core::State::with_contexts(vec![game, editor])),
            "game",
        );
        let state = say(state, "what can i say");

        let (state, _) = send_event(
            state,
            Event::Button {
                name: ButtonName::East,
                state: ButtonState::Pressed,
            },
        );
        assert!(state.command_overlay().is_none());
        assert!(
            state.overlay_owns_pad(),
            "pad must stay owned by overlay until closing button is released"
        );

        let (state, _) = send_event(
            state,
            Event::Button {
                name: ButtonName::East,
                state: ButtonState::Released,
            },
        );
        assert!(
            !state.overlay_owns_pad(),
            "releasing closing button must return pad to passthrough"
        );

        let state = say(focus(state, "editor"), "pop the hood");
        assert!(state.settings().open);
        let (state, _) = press(state, ButtonName::East);
        assert!(!state.settings().open);
    }

    #[test]
    fn passthrough_overlay_omits_context_and_global_buttons_and_enter() {
        let game = parse_context(concat!(
            "app_id = 'game'\n",
            "[pad]\npassthrough = true\n",
            "[buttons]\nwest = { key = 'r' }\n",
            "[ticker.buttons]\nsouth = 'Jump'\n",
            "[speech]\n'save' = { key = 's', mods = ['ctrl'] }\n",
        ))
        .unwrap();
        let global = parse_context("app_id = '*'\n[buttons]\nnorth = { key = 'f1' }\n").unwrap();
        let state = say(
            focus(
                State::new(tehuti_core::State::with_contexts(vec![game, global])),
                "game",
            ),
            "what can i say",
        );
        let overlay = state.command_overlay().unwrap();
        let context_items = &overlay.groups()[0].items;
        let global_items = &overlay.groups()[1].items;

        assert!(context_items.iter().any(|item| {
            item.pad_text().as_deref() == Some("A")
                && item.result_text() == "Jump"
                && item.action == EntryAction::None
        }));
        assert!(
            context_items
                .iter()
                .any(|item| item.voice.as_deref() == Some("save"))
        );
        assert!(
            !context_items
                .iter()
                .any(|item| item.pad_text().as_deref() == Some("X"))
        );
        assert!(
            !global_items
                .iter()
                .any(|item| item.pad_text().as_deref() == Some("Y"))
        );
        assert!(
            !global_items
                .iter()
                .any(|item| item.pad_text().as_deref() == Some("A"))
        );
    }

    #[test]
    fn columns_level_overlay_replaces_context_shoulders_with_column_actions() {
        let context = parse_context(concat!(
            "app_id = 'browser'\n",
            "[buttons]\n",
            "west = { key = 'r' }\n",
            "left_bumper = { key = 'tab', mods = ['ctrl', 'shift'] }\n",
        ))
        .unwrap();
        let (state, _) = send_event(
            State::new(tehuti_core::State::with_contexts(vec![context])),
            Event::Focus {
                app_id: Some("browser".into()),
                title: String::new(),
            },
        );
        let (state, _) = press(state, ButtonName::Guide);
        assert_eq!(state.core().level(), tehuti_core::Level::Columns);
        let (state, _) = send_event(
            state,
            Event::Speech {
                text: Text::new("what can i say".into()).unwrap(),
            },
        );
        let overlay = state.command_overlay().unwrap();
        let context_items = &overlay.groups()[0].items;
        let global_items = &overlay.groups()[1].items;

        assert!(
            context_items
                .iter()
                .any(|item| item.pad_text().as_deref() == Some("X")),
            "non-column context button should remain: {context_items:?}"
        );
        assert!(
            !context_items
                .iter()
                .any(|item| item.pad_text().as_deref() == Some("LB")),
            "Columns level must not list context LB mapping: {context_items:?}"
        );
        assert_eq!(
            global_items
                .iter()
                .filter(|item| item.pad_text().as_deref() == Some("LB"))
                .count(),
            1,
            "Columns level must list LB once in global group: {global_items:?}"
        );
    }

    #[test]
    fn mute_and_settings_entries_match_their_voice_destinations() {
        let context = parse_context("app_id = 'editor'\n[buttons]\n").unwrap();
        let base = send_event(
            State::new(tehuti_core::State::with_contexts(vec![context])),
            Event::Focus {
                app_id: Some("editor".into()),
                title: String::new(),
            },
        )
        .0;

        for (phrase, expected) in [
            ("mute", Effect::SetMute(true)),
            ("unmute", Effect::SetMute(false)),
            ("microphone mute", Effect::SetMicrophoneMute(true)),
            ("microphone on", Effect::SetMicrophoneMute(false)),
            (
                "configure",
                Effect::ConfigureCurrentContext {
                    app_id: Some("editor".into()),
                },
            ),
        ] {
            let (state, _) = send_event(
                base.clone(),
                Event::Speech {
                    text: Text::new("what can i say".into()).unwrap(),
                },
            );
            let state = select_voice_entry(state, phrase);
            let (state, effects) = press(state, ButtonName::South);
            assert!(state.command_overlay().is_none());
            assert!(
                effects.contains(&expected),
                "phrase {phrase:?} should emit {expected:?}, got {effects:?}"
            );
        }

        let (state, _) = send_event(
            base,
            Event::Speech {
                text: Text::new("what can i say".into()).unwrap(),
            },
        );
        let state = select_voice_entry(state, "pop the hood");
        let (state, _) = press(state, ButtonName::South);
        assert!(state.command_overlay().is_none());
        assert!(state.settings().open);
        assert_eq!(state.settings().page, Page::Categories);
    }

    #[test]
    fn overlay_reflects_focus_change_and_context_reload_while_open() {
        let app_a = parse_context("app_id = 'alpha'\n[buttons]\nwest = { key = 'a' }\n").unwrap();
        let app_b = parse_context("app_id = 'beta'\n[buttons]\nwest = { key = 'b' }\n").unwrap();
        let (state, _) = send_event(
            State::new(tehuti_core::State::with_contexts(vec![app_a, app_b])),
            Event::Focus {
                app_id: Some("alpha".into()),
                title: String::new(),
            },
        );
        let (state, _) = send_event(
            state,
            Event::Speech {
                text: Text::new("what can i say".into()).unwrap(),
            },
        );
        assert_eq!(state.command_overlay().unwrap().groups()[0].title, "alpha");

        let (mut state, _) = send_event(
            state,
            Event::Focus {
                app_id: Some("beta".into()),
                title: String::new(),
            },
        );
        assert_eq!(state.command_overlay().unwrap().groups()[0].title, "beta");

        let app_b_reloaded = parse_context("app_id = 'beta'\n[buttons]\nwest = { key = 'c' }\n").unwrap();
        state.core_mut().replace_contexts(vec![app_b_reloaded]);

        let (state, effects) = press(state, ButtonName::South);
        assert!(state.command_overlay().is_none());
        assert!(
            effects.contains(&Effect::Apply(Action::Key {
                key: KeyName::C,
                mods: Vec::new(),
            })),
            "expected reloaded beta action C in {effects:?}"
        );
        assert!(
            !effects.contains(&Effect::Apply(Action::Key {
                key: KeyName::A,
                mods: Vec::new(),
            })),
            "stale alpha action A must never run: {effects:?}"
        );
    }

    fn backspace_count(effects: &[Effect]) -> usize {
        effects
            .iter()
            .filter(|effect| {
                matches!(
                    effect,
                    Effect::Apply(Action::Key {
                        key: KeyName::Backspace,
                        mods,
                    }) if mods.is_empty()
                )
            })
            .count()
    }

    #[test]
    fn undo_dictation_entry_expands_to_backspaces_and_tracks_dictated_text() {
        let context = parse_context(concat!(
            "app_id = 'editor'\n",
            "[buttons]\n",
            "west = { undo_dictation = true }\n",
            "north = { key = 'a' }\n",
            "[speech]\n",
            "'hello' = { text = 'hello' }\n",
        ))
        .unwrap();
        let base = focus(
            State::new(tehuti_core::State::with_contexts(vec![context])),
            "editor",
        );

        let (closed, single_effects) = press(say(base.clone(), "what can i say"), ButtonName::South);
        assert!(closed.command_overlay().is_none());
        assert_eq!(
            backspace_count(&single_effects),
            1,
            "expected one Backspace, got {single_effects:?}"
        );
        assert!(
            !single_effects.contains(&Effect::Apply(Action::UndoDictation)),
            "raw UndoDictation must not leak to compositor: {single_effects:?}"
        );

        let dictated = say(base, "hello");
        let (_, multi_effects) = press(say(dictated.clone(), "what can i say"), ButtonName::South);
        assert_eq!(
            backspace_count(&multi_effects),
            5,
            "expected five Backspaces for 'hello', got {multi_effects:?}"
        );

        let (moved, _) = press(say(dictated, "what can i say"), ButtonName::DpadDown);
        let (after_key, _) = press(moved, ButtonName::South);
        let (_, reset_effects) = press(say(after_key, "what can i say"), ButtonName::South);
        assert_eq!(
            backspace_count(&reset_effects),
            1,
            "running a Key entry from the overlay must clear dictated length: {reset_effects:?}"
        );
    }

    #[test]
    fn columns_level_layout_units_show_their_voice_names_without_duplicates() {
        let context = parse_context("app_id = 'browser'\n[buttons]\n").unwrap();
        let state = focus(
            State::new(tehuti_core::State::with_contexts(vec![context])),
            "browser",
        );
        let (state, _) = press(state, ButtonName::Guide);
        assert_eq!(state.core().level(), tehuti_core::Level::Columns);
        let state = say(state, "what can i say");
        let overlay = state.command_overlay().unwrap();
        let global_items = &overlay.groups()[1].items;

        for (pad, voice) in [
            ("LS", "full width"),
            ("RS", "full screen"),
            ("Guide + Left", "move left"),
            ("Guide + Right", "move right"),
        ] {
            let matches: Vec<_> = global_items
                .iter()
                .filter(|item| item.voice.as_deref() == Some(voice))
                .collect();
            assert_eq!(
                matches.len(),
                1,
                "expected exactly one {voice:?} entry in global group: {global_items:?}"
            );
            assert_eq!(
                matches[0].pad_text().as_deref(),
                Some(pad),
                "expected {voice:?} to be attached to {pad:?}: {:?}",
                matches[0]
            );
        }
    }

    #[test]
    fn global_group_lists_layout_destinations_and_scratch_that() {
        let context = parse_context("app_id = 'editor'\n[buttons]\n").unwrap();
        let state = focus(
            State::new(tehuti_core::State::with_contexts(vec![context])),
            "editor",
        );
        let state = say(state, "what can i say");
        let overlay = state.command_overlay().unwrap();
        let global_items = &overlay.groups()[1].items;

        for voice in [
            "move left",
            "move right",
            "workspace <n>",
            "send to workspace <n>",
            "send to workspace <n> and stay",
            "scratch that",
        ] {
            assert!(
                global_items
                    .iter()
                    .any(|item| item.voice.as_deref() == Some(voice)),
                "expected {voice:?} in global group: {global_items:?}"
            );
        }

        let state = select_voice_entry(state, "scratch that");
        let (state, effects) = press(state, ButtonName::South);
        assert!(state.command_overlay().is_none());
        assert!(
            effects.contains(&Effect::Apply(Action::Key {
                key: KeyName::Backspace,
                mods: Vec::new(),
            })),
            "running 'scratch that' must emit Backspace, got {effects:?}"
        );
    }

    #[test]
    fn shadowed_global_speech_phrase_is_omitted_from_global_group() {
        let focused = parse_context(concat!(
            "app_id = 'browser'\n",
            "[speech]\n",
            "'reload' = { key = 'r', mods = ['ctrl'] }\n",
        ))
        .unwrap();
        let global = parse_context(concat!(
            "app_id = '*'\n",
            "[speech]\n",
            "'reload' = { key = 'f5' }\n",
            "'help' = { key = 'f1' }\n",
        ))
        .unwrap();
        let state = focus(
            State::new(tehuti_core::State::with_contexts(vec![focused, global])),
            "browser",
        );
        let state = say(state, "what can i say");
        let overlay = state.command_overlay().unwrap();
        let context_items = &overlay.groups()[0].items;
        let global_items = &overlay.groups()[1].items;

        assert!(
            context_items.iter().any(|item| {
                item.voice.as_deref() == Some("reload")
                    && item.action
                        == EntryAction::Protocol(Action::Key {
                            key: KeyName::R,
                            mods: vec![Modifier::Ctrl],
                        })
            }),
            "focused context should keep its own 'reload' mapping: {context_items:?}"
        );
        assert!(
            !global_items
                .iter()
                .any(|item| item.voice.as_deref() == Some("reload")),
            "shadowed global 'reload' phrase must not appear in global group: {global_items:?}"
        );
        assert!(
            global_items
                .iter()
                .any(|item| item.voice.as_deref() == Some("help")),
            "unshadowed global 'help' phrase should remain in global group: {global_items:?}"
        );
    }
}
