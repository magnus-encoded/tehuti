//! A Guide tap switches LB and RB between the focused app and column focus.

#[cfg(test)]
mod levels {
    use core::time::Duration;

    use proptest::prelude::*;
    use tehuti_core::{Level, State, step};
    use tehuti_protocol::{Action, ButtonName, ButtonState, Event, LayoutAction};

    const fn button(name: ButtonName, state: ButtonState) -> Event {
        Event::Button { name, state }
    }

    const fn tick(millis: u64) -> Event {
        Event::Tick {
            elapsed: Duration::from_millis(millis),
        }
    }

    fn run(mut state: State, events: &[Event]) -> (State, Vec<Action>) {
        let mut actions = Vec::new();
        for event in events {
            let (next, emitted) = step(state, event);
            state = next;
            actions.extend(emitted);
        }
        (state, actions)
    }

    fn tap() -> Vec<Event> {
        vec![
            button(ButtonName::Guide, ButtonState::Pressed),
            button(ButtonName::Guide, ButtonState::Released),
        ]
    }

    fn focus(app_id: &str) -> Event {
        Event::Focus {
            app_id: Some(app_id.into()),
            title: String::new(),
        }
    }

    fn bar_text(state: &State) -> String {
        state
            .bar()
            .segments()
            .last()
            .map_or_default(|segment| segment.text.clone())
    }

    #[test]
    fn starts_at_app_level_without_a_level_chip() {
        let state = State::new();
        assert_eq!(state.level(), Level::App);
        assert_eq!(bar_text(&state), "Desktop");
    }

    #[test]
    fn neither_level_adds_any_label_to_the_bar() {
        use tehuti_core::bar::{Segment, Tone};
        let (app, _) = run(State::new(), &[focus("org.example.Editor")]);
        let (columns, _) = run(app.clone(), &tap());
        for state in [app, columns] {
            for windows in [vec![], vec![("Notes".into(), true)]] {
                let bar = state.bar().clone().with_windows(windows.clone());
                let text = if state.level() == Level::Columns && !windows.is_empty() {
                    "Notes"
                } else {
                    "org.example.Editor"
                };
                assert_eq!(
                    bar.segments(),
                    vec![Segment {
                        text: text.into(),
                        tone: Tone::Context
                    }]
                );
            }
        }
    }

    #[test]
    fn columns_list_titles_in_order_and_mark_only_the_focused_window() {
        use tehuti_core::bar::{Segment, Tone};
        let (state, _) = run(State::new(), &tap());
        let bar = state.bar().clone().with_windows(vec![
            ("Notes".into(), false),
            ("Terminal".into(), true),
            ("Browser".into(), false),
        ]);
        assert_eq!(
            bar.segments(),
            vec![
                Segment {
                    text: "Notes".into(),
                    tone: Tone::Unfocused
                },
                Segment {
                    text: "Terminal".into(),
                    tone: Tone::Context
                },
                Segment {
                    text: "Browser".into(),
                    tone: Tone::Unfocused
                },
            ]
        );
        let app = State::new()
            .bar()
            .clone()
            .with_windows(vec![("Notes".into(), true)]);
        assert_eq!(app.segments().len(), 1);
        assert_eq!(app.segments()[0].text, "Desktop");
    }

    #[test]
    fn columns_level_moves_column_focus() {
        let (state, toggled) = run(State::new(), &tap());
        assert_eq!(toggled, Vec::new());
        assert_eq!(bar_text(&state), "Desktop");
        let (_, actions) = run(
            state,
            &[
                button(ButtonName::LeftBumper, ButtonState::Pressed),
                button(ButtonName::LeftBumper, ButtonState::Released),
                button(ButtonName::RightBumper, ButtonState::Pressed),
                button(ButtonName::RightBumper, ButtonState::Released),
            ],
        );
        assert_eq!(
            actions,
            vec![
                Action::Layout {
                    action: LayoutAction::FocusColumnLeft
                },
                Action::Layout {
                    action: LayoutAction::FocusColumnRight
                },
            ]
        );
    }

    #[test]
    fn columns_level_triggers_switch_workspaces_and_sticks_toggle_fullscreen_and_full_width() {
        let context = tehuti_protocol::parse_context(
            "app_id = 'app'\n[buttons]\n\
             left_trigger = { key = 'a' }\nright_trigger = { key = 'b' }\n\
             left_stick = { key = 'c' }\nright_stick = { key = 'd' }",
        )
        .unwrap();
        let (app, _) = run(State::with_contexts(vec![context]), &[focus("app")]);
        let (_, app_actions) = run(
            app.clone(),
            &[
                button(ButtonName::LeftTrigger, ButtonState::Pressed),
                button(ButtonName::RightStick, ButtonState::Pressed),
            ],
        );
        assert_eq!(
            app_actions,
            vec![
                Action::Key {
                    key: tehuti_protocol::KeyName::A,
                    mods: Vec::new()
                },
                Action::Key {
                    key: tehuti_protocol::KeyName::D,
                    mods: Vec::new()
                },
            ]
        );
        let (columns, _) = run(app, &tap());
        let sequence: Vec<Event> = [
            ButtonName::LeftTrigger,
            ButtonName::RightTrigger,
            ButtonName::LeftStick,
            ButtonName::RightStick,
        ]
        .into_iter()
        .flat_map(|name| {
            [
                button(name, ButtonState::Pressed),
                button(name, ButtonState::Released),
            ]
        })
        .collect();
        let (_, actions) = run(columns, &sequence);
        let expected: Vec<Action> = [
            LayoutAction::FocusWorkspaceUp,
            LayoutAction::FocusWorkspaceDown,
            LayoutAction::SwitchPresetColumnWidth,
            LayoutAction::ToggleFullscreen,
        ]
        .into_iter()
        .map(|action| Action::Layout { action })
        .collect();
        assert_eq!(actions, expected);
    }

    #[test]
    fn left_stick_at_the_columns_level_steps_a_full_width_column_through_the_presets() {
        use tehuti_core::layout::{
            Command, Layout, LayoutConfig, OutputGeometry, OutputId, Rect, WindowId, WindowRules, command_for,
        };
        let mut layout = Layout::new(LayoutConfig::default());
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        };
        layout
            .add_output(OutputId(0), OutputGeometry { area, usable: area }, None)
            .unwrap();
        layout.add_window(WindowId(0), WindowRules::default()).unwrap();
        layout.apply(Command::MaximizeColumn);
        let width = |current: &Layout| {
            current.snapshot().outputs[0].workspaces[0].columns[0].tiles[0]
                .tile
                .width
        };
        let mut widths = vec![width(&layout)];
        let (mut state, _) = run(State::new(), &tap());
        for _ in 0..4 {
            let (next, actions) = run(
                state,
                &[
                    button(ButtonName::LeftStick, ButtonState::Pressed),
                    button(ButtonName::LeftStick, ButtonState::Released),
                ],
            );
            state = next;
            for action in actions {
                if let Action::Layout { action } = action {
                    layout.apply(command_for(action));
                }
            }
            widths.push(width(&layout));
        }
        let [full, narrow, middle, wide, wrapped] = widths[..] else {
            panic!("expected five widths, got {widths:?}");
        };
        assert!(narrow < middle && middle < wide && wide < full, "{widths:?}");
        assert!((wrapped - narrow).abs() < 0.001, "{widths:?}");
    }

    #[test]
    fn guide_at_499_ms_taps_and_at_500_ms_opens_the_menu() {
        for (millis, level, menu_open) in [(499, Level::Columns, false), (500, Level::App, true)] {
            let (state, actions) = run(
                State::new(),
                &[
                    button(ButtonName::Guide, ButtonState::Pressed),
                    tick(millis),
                    button(ButtonName::Guide, ButtonState::Released),
                ],
            );
            assert_eq!(state.level(), level);
            assert_eq!(state.menu().is_some(), menu_open);
            assert_eq!(actions, Vec::<Action>::new());
        }
    }

    proptest! {
        #[test]
        fn guide_dpad_focuses_at_the_app_level_and_moves_at_the_columns_level(
            taps in 0usize..4,
            direction in 0usize..4,
        ) {
            let (name, focus, moving) = [
                (ButtonName::DpadUp, LayoutAction::FocusWorkspaceUp, LayoutAction::MoveColumnToWorkspaceUp),
                (ButtonName::DpadDown, LayoutAction::FocusWorkspaceDown, LayoutAction::MoveColumnToWorkspaceDown),
                (ButtonName::DpadLeft, LayoutAction::FocusColumnLeft, LayoutAction::MoveColumnLeft),
                (ButtonName::DpadRight, LayoutAction::FocusColumnRight, LayoutAction::MoveColumnRight),
            ][direction];
            let context = tehuti_protocol::parse_context(
                "app_id = '*'\n[buttons]\ndpad_up = { key = 'a' }\ndpad_down = { key = 'b' }\n\
                 dpad_left = { key = 'c' }\ndpad_right = { key = 'd' }",
            )
            .unwrap();
            let events: Vec<Event> = (0..taps).flat_map(|_| tap()).collect();
            let (state, _) = run(State::with_contexts(vec![context]), &events);
            let level = state.level();
            let (state, _) = step(state, &button(ButtonName::Guide, ButtonState::Pressed));
            let (state, actions) = step(state, &button(name, ButtonState::Pressed));
            let action = if level == Level::App { focus } else { moving };
            prop_assert_eq!(actions, vec![Action::Layout { action }]);
            let (_, released) = step(state, &button(name, ButtonState::Released));
            prop_assert_eq!(released, Vec::<Action>::new());
        }
    }

    #[test]
    fn a_held_chord_dpad_does_not_repeat_and_its_late_release_stays_in_the_chord() {
        let context =
            tehuti_protocol::parse_context("app_id = '*'\n[buttons]\ndpad_down = { key = 'b' }").unwrap();
        let (state, _) = step(
            State::with_contexts(vec![context]),
            &button(ButtonName::Guide, ButtonState::Pressed),
        );
        let (state, actions) = run(
            state,
            &[
                button(ButtonName::DpadDown, ButtonState::Pressed),
                button(ButtonName::DpadDown, ButtonState::Pressed),
                button(ButtonName::Guide, ButtonState::Released),
                button(ButtonName::DpadDown, ButtonState::Released),
            ],
        );
        assert_eq!(
            actions,
            vec![Action::Layout {
                action: LayoutAction::FocusWorkspaceDown
            }],
            "one move per hold, and the release after Guide never reaches the app"
        );
        let (_, mapped) = step(state, &button(ButtonName::DpadDown, ButtonState::Pressed));
        assert_ne!(
            mapped,
            Vec::<Action>::new(),
            "the next press reaches the app again"
        );
    }

    #[test]
    fn workspace_chord_cancels_the_guide_menu_and_level_tap() {
        for name in [
            ButtonName::DpadUp,
            ButtonName::DpadDown,
            ButtonName::DpadLeft,
            ButtonName::DpadRight,
        ] {
            for delay in [0, 500, 3000] {
                let (state, _) = run(
                    State::new(),
                    &[
                        button(ButtonName::Guide, ButtonState::Pressed),
                        button(name, ButtonState::Pressed),
                        button(name, ButtonState::Released),
                        tick(delay),
                    ],
                );
                assert!(state.menu().is_none());
                let (state, actions) = step(state, &button(ButtonName::Guide, ButtonState::Released));
                assert!(state.menu().is_none());
                assert_eq!(state.level(), Level::App);
                assert_eq!(actions, Vec::<Action>::new());
            }
        }
    }

    #[test]
    fn workspace_chord_preserves_the_three_second_quit() {
        let (state, actions) = run(
            State::new(),
            &[
                button(ButtonName::Guide, ButtonState::Pressed),
                button(ButtonName::Start, ButtonState::Pressed),
                tick(1500),
                button(ButtonName::DpadDown, ButtonState::Pressed),
                button(ButtonName::DpadDown, ButtonState::Released),
                tick(1499),
            ],
        );
        assert_eq!(
            actions,
            vec![Action::Layout {
                action: LayoutAction::FocusWorkspaceDown
            }]
        );
        let (state, quit) = step(state, &tick(1));
        assert_eq!(quit, vec![Action::Quit]);
        assert!(state.menu().is_none());
    }

    proptest! {
        #[test]
        fn each_tap_toggles(taps in 0usize..12, gap in 0u64..400) {
            let mut events = Vec::new();
            for _ in 0..taps {
                events.push(button(ButtonName::Guide, ButtonState::Pressed));
                events.push(tick(gap));
                events.push(button(ButtonName::Guide, ButtonState::Released));
            }
            let (state, _) = run(State::new(), &events);
            let expected = if taps % 2 == 0 { Level::App } else { Level::Columns };
            prop_assert_eq!(state.level(), expected);
        }

        #[test]
        fn escape_chord_quits_without_toggling(start_first in any::<bool>(), steps in 30u64..60) {
            let mut events = if start_first {
                vec![button(ButtonName::Start, ButtonState::Pressed), button(ButtonName::Guide, ButtonState::Pressed)]
            } else {
                vec![button(ButtonName::Guide, ButtonState::Pressed), button(ButtonName::Start, ButtonState::Pressed)]
            };
            events.extend((0..steps).map(|_| tick(100)));
            events.push(button(ButtonName::Guide, ButtonState::Released));
            events.push(button(ButtonName::Start, ButtonState::Released));
            let (state, actions) = run(State::new(), &events);
            prop_assert_eq!(actions, vec![Action::Quit]);
            prop_assert_eq!(state.level(), Level::App);
        }

        #[test]
        fn level_survives_focus_changes(apps in prop::collection::vec(prop::sample::select(vec!["atlas", "nova", "orbit"]), 0..10)) {
            let mut events = tap();
            events.extend(apps.iter().map(|app| focus(app)));
            let (state, _) = run(State::new(), &events);
            prop_assert_eq!(state.level(), Level::Columns);
            prop_assert_eq!(bar_text(&state), apps.last().copied().unwrap_or("Desktop"));
        }
    }
}
