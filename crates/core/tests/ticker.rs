//! The mapping ticker lists what the focused context maps and scrolls only while shown.

#[cfg(test)]
mod tests {
    use core::time::Duration;
    use proptest::prelude::*;
    use tehuti_core::{
        Level, State, step,
        ticker::{self, PadFamily},
    };
    use tehuti_protocol::{Context, Event, parse_context};

    const GLOBAL: &str = r#"
app_id = "*"
push_to_talk = ["record", "start"]

[ticker]
enabled = true

[buttons]
east = { key = "escape" }
left_bumper = { layout = "focus-column-left" }

[speech]
"Lavere lyd." = { launch = "tehuti-volume-down.desktop" }
"Skru ned lyden." = { launch = "tehuti-volume-down.desktop" }
"Lukk." = { close = "focused" }
"Pause." = { key = "p", mods = ["ctrl"] }
"#;

    const GAME: &str = r#"
app_id = "org.example.Game"

[buttons]
south = { key = "x", hold = true }
dpad_up = { key = "up", hold = true }
right_stick = { ticker = "toggle" }

[speech]
"Lagre spillet." = { key = "f1", mods = ["shift"], icon = "💾" }
"Lagre." = { key = "f1", mods = ["shift"], icon = "💾" }
"Pause." = { key = "p", mods = ["ctrl"], icon = "⏸" }
"Last spillet." = { key = "f1" }
"#;

    fn contexts(sources: &[&str]) -> Vec<Context> {
        sources
            .iter()
            .map(|source| parse_context(source).unwrap())
            .collect()
    }

    fn texts(entries: &[ticker::Entry]) -> Vec<String> {
        entries.iter().map(|entry| entry.text(|_| true)).collect()
    }

    fn focus(state: State, app_id: &str) -> State {
        step(
            state,
            &Event::Focus {
                app_id: Some(app_id.into()),
                title: String::new(),
            },
        )
        .0
    }

    fn tick(state: State, millis: u64) -> State {
        step(
            state,
            &Event::Tick {
                elapsed: Duration::from_millis(millis),
            },
        )
        .0
    }

    #[test]
    fn nintendo_ticker_places_default_enter_on_a_and_keeps_configured_positions() {
        let contexts = contexts(&["app_id = 'editor'\n[buttons]\nsouth = { key = 'x' }"]);
        assert_eq!(
            texts(&ticker::entries(
                &contexts,
                Some("editor"),
                PadFamily::Nintendo,
                Level::App
            )),
            ["B -> [X]", "A -> [⏎]", "Capture -> 🎤"]
        );
    }

    #[test]
    fn a_bound_paddle_shows_in_the_ticker_on_every_pad() {
        let contexts = contexts(&["app_id = 'editor'\n[buttons]\npaddle_2 = { key = 'x' }"]);
        for family in [PadFamily::Letters, PadFamily::Symbols, PadFamily::Nintendo] {
            let shown = texts(&ticker::entries(&contexts, Some("editor"), family, Level::App));
            assert!(shown.contains(&"P2 -> [X]".to_owned()), "{shown:?}");
        }
    }

    #[test]
    fn buttons_use_the_pads_names_and_fall_back_to_the_global_context() {
        let contexts = contexts(&[GLOBAL, GAME]);
        assert_eq!(
            texts(&ticker::entries(
                &contexts,
                Some("org.example.Game"),
                PadFamily::Symbols,
                Level::App
            )),
            [
                "Cross -> [X] hold",
                "Circle -> [Esc]",
                "Up -> [\u{2191}] hold",
                "L1 -> Column left",
                "R3 -> \u{1f4dc}",
                "Options -> \u{1f3a4}",
                "Record -> \u{1f3a4}",
                "\"Lagre\" / \"Lagre spillet\" -> \u{1f4be}",
                "\"Lavere lyd\" / \"Skru ned lyden\" -> \u{1f509}",
                "\"Lukk\" -> \u{274c}",
                "\"Pause\" -> \u{23f8}",
                "\"Last spillet\" -> [F1]",
            ]
        );
        let lettered = ticker::entries(
            &contexts,
            Some("org.example.Game"),
            PadFamily::Letters,
            Level::App,
        );
        assert_eq!(lettered[0].text(|_| true), "A -> [X] hold");
        assert_eq!(lettered[1].text(|_| true), "B -> [Esc]");
    }

    #[test]
    fn buttons_are_symbols_in_the_pads_colours_and_keys_are_keycaps() {
        use tehuti_protocol::ButtonName;
        use ticker::{Direction, Piece, Shape};
        let symbolic = PadFamily::Symbols;
        let Piece::Glyph { shape, colour } = symbolic.piece(ButtonName::South) else {
            panic!("Cross is a symbol");
        };
        assert_eq!(shape, Shape::Cross, "South on a symbolic pad is the cross");
        assert!(colour.2 > colour.0, "the cross is blue: {colour:?}");
        let Piece::Glyph {
            shape: letter_shape,
            colour: green,
        } = PadFamily::Letters.piece(ButtonName::South)
        else {
            panic!("A is a symbol");
        };
        assert_eq!(
            letter_shape,
            Shape::Disc('A'),
            "South on an lettered pad is a lettered disc"
        );
        assert!(green.1 > green.0 && green.1 > green.2, "A is green: {green:?}");
        assert!(
            matches!(
                symbolic.piece(ButtonName::DpadLeft),
                Piece::Glyph {
                    shape: Shape::Dpad(Direction::Left),
                    ..
                }
            ),
            "the D-pad is drawn"
        );
        assert_eq!(
            symbolic.piece(ButtonName::LeftBumper),
            Piece::Chip("L1".into()),
            "bumpers are chips"
        );
        assert_eq!(
            ticker::action_pieces(&tehuti_protocol::Action::Key {
                key: tehuti_protocol::KeyName::O,
                mods: vec![tehuti_protocol::Modifier::Ctrl],
            }),
            [
                Piece::Key("Ctrl".into()),
                Piece::Text("+".into()),
                Piece::Key("O".into())
            ],
            "a chord is keycaps joined by +"
        );
        assert_eq!(
            ticker::key_cap(tehuti_protocol::KeyName::Enter),
            "\u{23ce}",
            "Enter is a return symbol"
        );
        assert_eq!(
            ticker::key_cap(tehuti_protocol::KeyName::Backspace),
            "\u{232b}",
            "Backspace is its symbol"
        );
    }

    #[test]
    fn south_shows_the_global_enter_when_nothing_maps_it() {
        let contexts = contexts(&[GLOBAL]);
        let entries = ticker::entries(
            &contexts,
            Some("org.example.Terminal"),
            PadFamily::Letters,
            Level::App,
        );
        assert_eq!(entries[0].text(|_| true), "A -> [\u{23ce}]");
    }

    #[test]
    fn columns_level_shows_bumpers_moving_focus() {
        let contexts = contexts(&[GLOBAL, GAME]);
        let entries = texts(&ticker::entries(
            &contexts,
            Some("org.example.Game"),
            PadFamily::Letters,
            Level::Columns,
        ));
        assert!(entries.contains(&"RB -> Column right".to_owned()), "{entries:?}");
    }

    #[test]
    fn columns_level_shows_default_layout_chords_with_the_pads_names() {
        let contexts = contexts(&[GLOBAL]);
        let letter_entries = ticker::entries(
            &contexts,
            Some("org.example.App"),
            PadFamily::Letters,
            Level::Columns,
        );
        let letters = texts(&letter_entries);
        for expected in [
            "LB -> Column left",
            "RB -> Column right",
            "LT -> Workspace up",
            "RT -> Workspace down",
            "LS -> Full width",
            "RS -> \u{26f6}",
            "Guide + Up -> Move up",
            "Guide + Down -> Move down",
            "Guide + Left -> Move left",
            "Guide + Right -> Move right",
        ] {
            assert!(
                letters.contains(&expected.to_owned()),
                "missing {expected} in {letters:?}"
            );
        }
        let letter_words: Vec<String> = letter_entries.iter().map(|entry| entry.text(|_| false)).collect();
        assert!(
            letter_words.contains(&"RS -> Full screen".to_owned()),
            "fullscreen fallback names the voice unit: {letter_words:?}"
        );
        let symbols = texts(&ticker::entries(
            &contexts,
            Some("org.example.App"),
            PadFamily::Symbols,
            Level::Columns,
        ));
        for expected in [
            "L1 -> Column left",
            "R1 -> Column right",
            "L2 -> Workspace up",
            "R2 -> Workspace down",
            "L3 -> Full width",
            "R3 -> \u{26f6}",
            "Guide + Left -> Move left",
        ] {
            assert!(
                symbols.contains(&expected.to_owned()),
                "missing {expected} in {symbols:?}"
            );
        }
    }

    #[test]
    fn an_icon_the_renderer_cannot_draw_falls_back_to_its_word() {
        let contexts = contexts(&[GLOBAL, GAME]);
        let entries = ticker::entries(
            &contexts,
            Some("org.example.Game"),
            PadFamily::Letters,
            Level::App,
        );
        let words: Vec<String> = entries.iter().map(|entry| entry.text(|_| false)).collect();
        assert!(
            words.contains(&"\"Lagre\" / \"Lagre spillet\" -> Save".to_owned()),
            "{words:?}"
        );
        assert!(
            words.contains(&"\"Lavere lyd\" / \"Skru ned lyden\" -> Vol-".to_owned()),
            "{words:?}"
        );
        assert!(
            words.contains(&"\"Last spillet\" -> [F1]".to_owned()),
            "{words:?}"
        );
    }

    #[test]
    fn an_unknown_icon_falls_back_to_the_action() {
        let contexts = contexts(&[
            "app_id = 'a'\n[ticker]\nenabled = true\n[buttons]\n[speech]\n'Hopp' = { key = 'space', icon = '🦘' }",
        ]);
        let entries = ticker::entries(&contexts, Some("a"), PadFamily::Letters, Level::App);
        assert_eq!(entries.last().unwrap().text(|_| false), "\"Hopp\" -> [Space]");
        assert_eq!(entries.last().unwrap().text(|_| true), "\"Hopp\" -> \u{1f998}");
    }

    #[test]
    fn icons_mode_lists_only_phrases_with_icons() {
        let game = format!("{GAME}\n[ticker]\nspeech = 'icons'\n");
        let contexts = contexts(&[GLOBAL, &game]);
        let entries = texts(&ticker::entries(
            &contexts,
            Some("org.example.Game"),
            PadFamily::Letters,
            Level::App,
        ));
        assert!(
            !entries.iter().any(|entry| entry.contains("Last spillet")),
            "{entries:?}"
        );
        assert!(entries.iter().any(|entry| entry.contains("Lagre")), "{entries:?}");
    }

    #[test]
    fn passthrough_says_the_pad_belongs_to_the_application() {
        let contexts = contexts(&[
            GLOBAL,
            "app_id = 'game'\n[buttons]\n[pad]\npassthrough = true\npush_to_talk = ['select', 'left_bumper']",
        ]);
        let entries = texts(&ticker::entries(
            &contexts,
            Some("game"),
            PadFamily::Letters,
            Level::App,
        ));
        assert_eq!(entries[..2], ["Pad -> app", "Hold View + LB -> \u{1f3a4}"]);
    }

    #[test]
    fn columns_level_talk_label_names_the_context_own_chord() {
        let contexts = contexts(&[
            "app_id = '*'\npush_to_talk = ['start']\n[buttons]",
            "app_id = 'game'\n[buttons]\n[pad]\npush_to_talk = ['select', 'left_bumper']",
        ]);
        let entries = texts(&ticker::entries(
            &contexts,
            Some("game"),
            PadFamily::Letters,
            Level::Columns,
        ));
        let talk: Vec<_> = entries
            .iter()
            .filter(|entry| entry.contains('\u{1f3a4}'))
            .collect();
        assert!(talk.iter().any(|entry| entry.starts_with("View")), "{entries:?}");
        assert!(talk.iter().any(|entry| entry.starts_with("LB")), "{entries:?}");
        assert!(!talk.iter().any(|entry| entry.starts_with("Menu")), "{entries:?}");
    }

    #[test]
    fn columns_level_lists_buttons_for_a_passthrough_context() {
        let contexts = contexts(&[GLOBAL, "app_id = 'game'\n[buttons]\n[pad]\npassthrough = true"]);
        let entries = texts(&ticker::entries(
            &contexts,
            Some("game"),
            PadFamily::Letters,
            Level::Columns,
        ));
        assert!(!entries.iter().any(|entry| entry == "Pad -> app"), "{entries:?}");
    }

    #[test]
    fn passthrough_columns_level_hides_global_button_mappings() {
        let contexts = contexts(&[
            GLOBAL,
            "app_id = 'game'\n[buttons]\nnorth = { key = 'x' }\n[pad]\npassthrough = true",
        ]);
        let entries = texts(&ticker::entries(
            &contexts,
            Some("game"),
            PadFamily::Letters,
            Level::Columns,
        ));
        assert!(!entries.iter().any(|entry| entry.contains("Esc")), "{entries:?}");
        assert!(
            !entries.iter().any(|entry| entry.starts_with("A ")),
            "{entries:?}"
        );
        assert!(entries.iter().any(|entry| entry.starts_with("Y ")), "{entries:?}");
    }

    #[test]
    fn button_labels_show_in_passthrough_and_elsewhere() {
        let game = "app_id = 'game'\n[buttons]\n[pad]\npassthrough = true\n[ticker.buttons]\nsouth = 'Primary'\nleft_bumper = 'Wings'";
        let contexts = contexts(&[GLOBAL, game]);
        let entries = texts(&ticker::entries(
            &contexts,
            Some("game"),
            PadFamily::Letters,
            Level::App,
        ));
        assert_eq!(entries[2..4], ["A -> Primary", "LB -> Wings"]);
        let plain = self::contexts(&[
            GLOBAL,
            "app_id = 'g'\n[buttons]\n[ticker.buttons]\nsouth = 'Jump'",
        ]);
        let plain_entries = texts(&ticker::entries(
            &plain,
            Some("g"),
            PadFamily::Letters,
            Level::App,
        ));
        assert!(
            plain_entries.contains(&"A -> Jump".to_owned()),
            "{plain_entries:?}"
        );
    }

    #[test]
    fn own_speech_skips_global_phrases() {
        let contexts = contexts(&[
            GLOBAL,
            "app_id = 'g'\n[buttons]\n[ticker]\nspeech = 'own'\n[speech]\n'Hopp.' = { key = 'space' }",
        ]);
        let entries = texts(&ticker::entries(
            &contexts,
            Some("g"),
            PadFamily::Letters,
            Level::App,
        ));
        assert!(entries.iter().any(|entry| entry.contains("Hopp")), "{entries:?}");
        assert!(!entries.iter().any(|entry| entry.contains("Lukk")), "{entries:?}");
    }

    #[test]
    fn the_ticker_is_off_unless_a_context_turns_it_on() {
        let off = State::with_contexts(contexts(&["app_id = '*'\n[buttons]\neast = { key = 'escape' }"]));
        assert!(off.bar().ticker().is_none(), "off by default");
        let global = State::with_contexts(contexts(&[
            GLOBAL,
            "app_id = 'quiet'\n[buttons]\n[ticker]\nenabled = false",
        ]));
        assert!(
            global.bar().ticker().is_some(),
            "the desktop uses the global choice"
        );
        assert!(
            focus(global, "quiet").bar().ticker().is_none(),
            "a context overrides the global choice"
        );
    }

    #[test]
    fn focus_and_reload_replace_the_entries() {
        let state = focus(
            State::with_contexts(contexts(&[GLOBAL, GAME])),
            "org.example.Game",
        );
        let first = state.bar().ticker().unwrap().entries;
        assert_eq!(first[0].text(|_| true), "A -> [X] hold");
        let mut state = focus(state, "org.example.Terminal");
        assert_eq!(
            state.bar().ticker().unwrap().entries[0].text(|_| true),
            "A -> [\u{23ce}]"
        );
        state.replace_contexts(contexts(&[
            &GLOBAL.replace("east = { key = \"escape\" }", "south = { key = \"space\" }")
        ]));
        assert_eq!(
            state.bar().ticker().unwrap().entries[0].text(|_| true),
            "A -> [Space]"
        );
        state.set_pad_family(PadFamily::Symbols);
        assert_eq!(
            state.bar().ticker().unwrap().entries[0].text(|_| true),
            "Cross -> [Space]"
        );
    }

    const NAMED_GAME: &str = r#"
app_id = "game"

[buttons]
south = { key = "enter", hold = true }
west = { key = "backspace" }
north = { key = "s", mods = ["ctrl"] }
east = { key = "escape" }
dpad_up = { key = "up" }

[ticker.names]
enter = "Jump"
backspace = "Action"
"ctrl+s" = "Save"
"#;

    #[test]
    fn named_keys_show_as_text_and_others_keep_their_keycap() {
        let contexts = contexts(&[GLOBAL, NAMED_GAME]);
        let entries = ticker::entries(&contexts, Some("game"), PadFamily::Letters, Level::App);
        let texts = texts(&entries);
        assert_eq!(texts[0], "A -> Jump hold");
        assert!(texts.contains(&"X -> Action".to_owned()), "{texts:?}");
        assert!(texts.contains(&"Y -> Save".to_owned()), "{texts:?}");
        assert!(texts.contains(&"B -> [Esc]".to_owned()), "{texts:?}");
        assert!(texts.contains(&"Up -> [\u{2191}]".to_owned()), "{texts:?}");
        let jump = &entries[0].result;
        assert_eq!(jump[0], ticker::Piece::Text("Jump".into()));
        assert_eq!(jump[1], ticker::Piece::Dim("hold".into()));
        assert!(
            ticker::entries(
                &contexts,
                Some("org.example.Terminal"),
                PadFamily::Letters,
                Level::App
            )
            .iter()
            .all(|entry| !entry.text(|_| true).contains("Jump"))
        );
    }

    #[test]
    fn names_do_not_touch_speech_and_reload_updates_them() {
        let with_speech = NAMED_GAME.replace(
            "[ticker.names]",
            "[speech]\n\"Hopp.\" = { key = \"enter\" }\n[ticker.names]",
        );
        let mut state = focus(State::with_contexts(contexts(&[GLOBAL, &with_speech])), "game");
        let texts_now = texts(&state.bar().ticker().unwrap().entries);
        assert!(
            texts_now.contains(&"\"Hopp\" -> [\u{23ce}]".to_owned()),
            "{texts_now:?}"
        );
        state.replace_contexts(contexts(&[GLOBAL, &with_speech.replace("\"Jump\"", "\"Leap\"")]));
        assert_eq!(
            state.bar().ticker().unwrap().entries[0].text(|_| true),
            "A -> Leap hold"
        );
    }

    #[test]
    fn scroll_steps_advance_four_times_a_second_and_restart_on_focus() {
        let state = State::with_contexts(contexts(&[GLOBAL, GAME]));
        let state = tick(state, 249);
        assert_eq!(state.bar().ticker().unwrap().step, 0, "under one step");
        let state = tick(state, 1);
        assert_eq!(state.bar().ticker().unwrap().step, 1);
        let state = tick(state, 750);
        assert_eq!(state.bar().ticker().unwrap().step, 4);
        let state = focus(state, "org.example.Game");
        assert_eq!(
            state.bar().ticker().unwrap().step,
            0,
            "new entries start from the beginning"
        );
    }

    #[test]
    fn a_toggle_hides_the_ticker_across_focus_and_stops_its_clock() {
        let mut state = focus(
            State::with_contexts(contexts(&[GLOBAL, GAME])),
            "org.example.Game",
        );
        state.toggle_ticker();
        let state = tick(state, 1000);
        assert!(state.bar().ticker().is_none());
        let mut state = focus(state, "org.example.Terminal");
        assert!(state.bar().ticker().is_none(), "hiding outlasts focus changes");
        state.toggle_ticker();
        assert_eq!(
            state.bar().ticker().unwrap().step,
            0,
            "hidden time does not scroll"
        );
    }

    #[test]
    fn a_disabled_ticker_leaves_the_bar_unchanged_by_time() {
        let state = State::with_contexts(contexts(&["app_id = '*'\n[buttons]"]));
        let before = state.bar().clone();
        assert_eq!(tick(state, 10_000).bar(), &before, "nothing to redraw");
    }

    #[test]
    fn tmux_context_lists_both_pad_steps_and_voice_units_in_the_ticker() {
        let tmux_source = include_str!("../../../examples/tmux/context.toml");
        let global_source = include_str!("../../../examples/global/context.toml");
        let contexts = contexts(&[global_source, tmux_source]);
        assert!(ticker::enabled(&contexts, Some("tmux")));
        let entries = texts(&ticker::entries(
            &contexts,
            Some("tmux"),
            PadFamily::Letters,
            Level::App,
        ));
        for expected in [
            "LB -> Prev window",
            "RB -> Next window",
            "Up -> Pane up",
            "Down -> Pane down",
            "Left -> Pane left",
            "Right -> Pane right",
            "X -> Cycle layout",
            "\"Split right\" -> [Ctrl] + [B] [%]",
            "\"Split below\" -> [Ctrl] + [B] [\"]",
            "\"Window <number>\" -> [Ctrl] + [B] \"{number}\"",
            "\"Zoom pane\" -> [Ctrl] + [B] [Z]",
            "\"Detach\" -> [Ctrl] + [B] [D]",
            "\"Copy\" -> [Ctrl] + [Shift] + [C]",
            "\"Paste\" -> [Ctrl] + [Shift] + [V]",
        ] {
            assert!(
                entries.contains(&expected.to_owned()),
                "missing {expected} in {entries:#?}"
            );
        }
        let tmux = parse_context(tmux_source).unwrap();
        for mapping in tmux.speech_mappings() {
            let quoted = format!("\"{}\"", mapping.phrase);
            assert!(
                entries.iter().any(|entry| entry.starts_with(&quoted)),
                "ticker must show the voice name {quoted} in {entries:#?}"
            );
        }
    }

    #[test]
    fn neovim_title_selects_its_pad_and_voice_names_in_the_ticker() {
        let source = include_str!("../../../examples/neovim/context.toml");
        let configured = || State::with_contexts(contexts(&[source]));
        for (app_id, title) in [("foot", "shell"), ("other", "nvim"), ("foot", "file - nvim")] {
            let (state, _) = step(
                configured(),
                &Event::Focus {
                    app_id: Some(app_id.into()),
                    title: title.into(),
                },
            );
            assert!(state.bar().ticker().is_none());
        }
        let (state, _) = step(
            configured(),
            &Event::Focus {
                app_id: Some("foot".into()),
                title: "notes.md (~/docs) - Nvim".into(),
            },
        );
        let entries = texts(&state.bar().ticker().unwrap().entries);
        for expected in [
            "LB -> Previous buffer",
            "RB -> Next buffer",
            "Up -> Split up",
            "Down -> Split down",
            "Left -> Split left",
            "Right -> Split right",
            "A -> Next match",
            "X -> Previous match",
            "B -> Undo",
            "View -> Normal mode",
            "R↑ -> [Esc] [Ctrl] + [Y]",
            "R↓ -> [Esc] [Ctrl] + [E]",
            "\"Find file\" -> \u{1f4c2}",
            "\"Save\" -> \u{1f4be}",
        ] {
            assert!(
                entries.contains(&expected.to_owned()),
                "missing {expected}: {entries:#?}"
            );
        }
    }

    #[test]
    fn neovim_ticker_speech_words_read_true_and_omit_uniconed_phrases() {
        let source = include_str!("../../../examples/neovim/context.toml");
        let (state, _) = step(
            State::with_contexts(contexts(&[source])),
            &Event::Focus {
                app_id: Some("foot".into()),
                title: "notes.md (~/docs) - Nvim".into(),
            },
        );
        let ticker_entries = state.bar().ticker().unwrap().entries;
        let entries = texts(&ticker_entries);
        let fallback: Vec<String> = ticker_entries.iter().map(|entry| entry.text(|_| false)).collect();
        for expected in ["\"Find file\" -> Open", "\"Save\" -> Save"] {
            assert!(
                fallback.contains(&expected.to_owned()),
                "missing {expected}: {fallback:#?}"
            );
        }
        for omitted in [
            "\"Save and quit\"",
            "\"Go to line <number>\"",
            "\"Split right\"",
            "\"Split below\"",
        ] {
            assert!(
                !entries.iter().any(|entry| entry.starts_with(omitted)),
                "unexpected {omitted} in {entries:#?}"
            );
        }
        for wrong_word in ["Close", "Restart", "Load"] {
            assert!(
                !fallback.iter().any(|entry| entry.contains(wrong_word)),
                "unexpected {wrong_word} in {fallback:#?}"
            );
        }
    }

    #[test]
    fn text_that_fits_stays_still() {
        for step in [0, 1, 99] {
            assert_eq!(ticker::scroll_offset(step, 100, 100, 6, 48), 0);
        }
    }

    #[test]
    fn ticker_holds_still_before_scrolling() {
        for step in 0..ticker::DWELL_STEPS {
            assert_eq!(ticker::scroll_offset(step, 500, 100, 6, 48), 0);
        }
        assert_eq!(ticker::scroll_offset(ticker::DWELL_STEPS, 500, 100, 6, 48), 6);
        assert_eq!(ticker::scroll_offset(18, 500, 100, 6, 48), 66);
    }

    #[test]
    fn ticker_holds_again_after_each_wrap() {
        assert_eq!(ticker::scroll_offset(98, 500, 100, 6, 48), 546);
        for period_start in [99u64, 198, 297] {
            for step in period_start..period_start.saturating_add(ticker::DWELL_STEPS) {
                assert_eq!(ticker::scroll_offset(step, 500, 100, 6, 48), 0);
            }
            assert_eq!(
                ticker::scroll_offset(period_start.saturating_add(ticker::DWELL_STEPS), 500, 100, 6, 48),
                6
            );
        }
    }

    proptest! {
        #[test]
        fn the_offset_stays_inside_one_repeat(
            step in any::<u64>(),
            content in 1..10_000usize,
            viewport in 1..2_000usize,
            pixels in 1..16usize,
            gap in 0..200usize,
        ) {
            let offset = ticker::scroll_offset(step, content, viewport, pixels, gap);
            prop_assert!(offset < content.saturating_add(gap).max(pixels.saturating_add(1)), "{offset} wraps after {content} + {gap}");
        }

        #[test]
        fn every_hold_lasts_exactly_the_dwell_then_moves_by_one_step(
            viewport in 1..2_000usize,
            extra_width in 1..3_000usize,
            gap in 0..200usize,
        ) {
            let content = viewport.saturating_add(extra_width);
            let mut held_steps = 1u64;
            let mut previous = 0;
            let mut wraps = 0u64;
            let observation_steps = u64::try_from(content.saturating_add(gap)).unwrap()
                .saturating_add(ticker::DWELL_STEPS)
                .saturating_mul(3);
            for step in 1..observation_steps {
                let offset = ticker::scroll_offset(step, content, viewport, ticker::STEP_PIXELS, gap);
                if offset == 0 {
                    if previous > 0 {
                        wraps = wraps.saturating_add(1);
                        held_steps = 0;
                    }
                    held_steps = held_steps.saturating_add(1);
                    prop_assert!(held_steps <= ticker::DWELL_STEPS);
                } else if previous == 0 {
                    prop_assert_eq!(held_steps, ticker::DWELL_STEPS);
                    prop_assert_eq!(offset, ticker::STEP_PIXELS);
                } else {
                    prop_assert_eq!(offset.checked_sub(previous), Some(ticker::STEP_PIXELS));
                }
                previous = offset;
            }
            prop_assert!(wraps >= 3);
        }
    }
}
