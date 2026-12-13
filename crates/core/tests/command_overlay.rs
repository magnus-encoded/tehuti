#[cfg(test)]
mod command_overlay {
    use core::time::Duration;
    use tehuti_core::{
        command_overlay::GroupKind,
        dispatch::{Effect, Input, State, step},
        pad::PadFamily,
        quick_info::InfoItem,
    };
    use tehuti_protocol::{ButtonName, ButtonState, Event, Text, parse_context};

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
        while state
            .command_overlay()
            .and_then(|open| open.selected_item())
            .and_then(|item| item.voice.as_deref())
            != Some("what time is it")
        {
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
}
