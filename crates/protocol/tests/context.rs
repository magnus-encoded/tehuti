//! Configuration boundary properties.

#[cfg(test)]
mod context {
    use proptest::prelude::*;
    use tehuti_protocol::{KeyName, parse_context};

    #[test]
    fn window_size_logging_is_opt_in_and_validated() {
        let base = "app_id = 'org.example.App'\nbuttons = {}";
        assert!(!parse_context(base).unwrap().log_window_size());
        for (value, expected) in [("true", true), ("false", false)] {
            let context = parse_context(&format!("{base}\n[log]\nwindow_size = {value}")).unwrap();
            assert_eq!(context.log_window_size(), expected);
        }
        assert!(parse_context(&format!("{base}\n[log]\nwindow_size = 'true'")).is_err());
        assert!(parse_context(&format!("{base}\n[log]\nwindow_sizes = true")).is_err());
    }

    #[test]
    fn restart_phrase_requires_true_and_disables_fuzzy_matching() {
        let context = parse_context(
            "app_id = '*'
buttons = {}
[speech]
restart = { restart = true }",
        )
        .unwrap();
        assert_eq!(
            context.speech_action("restart"),
            Some(tehuti_protocol::Action::Restart)
        );
        assert!(tehuti_protocol::destructive(&tehuti_protocol::Action::Restart));
        assert!(
            parse_context(
                "app_id = '*'
buttons = {}
[speech]
restart = { restart = false }"
            )
            .is_err()
        );
    }

    #[test]
    fn window_sizes_accept_fractions_and_named_presets() {
        let plain = parse_context("app_id = 'org.example.App'\nbuttons = {}").unwrap();
        assert_eq!(plain.window_column_width(), None);
        assert_eq!(plain.window_height(), None);
        for (value, expected) in [
            ("0.5", 0.5),
            ("1", 1.0),
            ("'one-third'", 0.333_333_333_333_333_3),
            ("'one-half'", 0.5),
            ("'two-thirds'", 0.666_666_666_666_666_6),
            ("'full'", 1.0),
        ] {
            let context = parse_context(&format!("app_id = 'org.example.App'\nbuttons = {{}}\n[window]\ncolumn_width = {value}\nheight = {value}")).unwrap();
            assert_eq!(context.window_column_width(), Some(expected), "{value}");
            assert_eq!(context.window_height(), Some(expected), "{value}");
        }
        for value in [
            "0",
            "-0.1",
            "1.1",
            "nan",
            "inf",
            "'half'",
            "true",
            "{ preset = 1 }",
        ] {
            for key in ["column_width", "height"] {
                assert!(
                    parse_context(&format!(
                        "app_id = 'org.example.App'\nbuttons = {{}}\n[window]\n{key} = {value}"
                    ))
                    .is_err(),
                    "{key}: {value}"
                );
            }
        }
    }

    const WIDTH_BASE: &str = "app_id = 'org.example.Game'\nbuttons = {}\n[window]\n";

    #[test]
    fn window_width_accepts_exact_fraction_strings() {
        use tehuti_protocol::WindowWidth;
        let context = parse_context(&format!("{WIDTH_BASE}width = \"2/3\"")).unwrap();
        assert_eq!(context.window_width(), Some(WindowWidth::Fraction(2.0 / 3.0)));
        assert_eq!(context.window_column_width(), Some(2.0 / 3.0));
        let one = parse_context(&format!("{WIDTH_BASE}width = \"1\"")).unwrap();
        assert_eq!(one.window_width(), Some(WindowWidth::Fraction(1.0)));
        for bad in [
            "\"1/0\"", "\"3/2\"", "\"0/3\"", "\"a/b\"", "0.0", "1.5", "-1", "0",
        ] {
            assert!(
                parse_context(&format!("{WIDTH_BASE}width = {bad}")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn window_width_keeps_pixels_and_decimals_apart_from_fractions() {
        use tehuti_protocol::WindowWidth;
        let pixels = parse_context(&format!("{WIDTH_BASE}width = 1280")).unwrap();
        assert_eq!(pixels.window_width(), Some(WindowWidth::Pixels(1280)));
        let decimal = parse_context(&format!("{WIDTH_BASE}width = 0.667")).unwrap();
        assert_eq!(decimal.window_width(), Some(WindowWidth::Decimal(0.667)));
        let whole = parse_context(&format!("{WIDTH_BASE}width = 1")).unwrap();
        assert_eq!(whole.window_width(), Some(WindowWidth::Fraction(1.0)));
    }

    #[test]
    fn nearest_fraction_picks_simple_fractions() {
        use tehuti_protocol::nearest_fraction;
        assert_eq!(nearest_fraction(1280.0 / 1920.0), (2, 3));
        assert_eq!(nearest_fraction(0.667), (2, 3));
        assert_eq!(nearest_fraction(0.5), (1, 2));
        assert_eq!(nearest_fraction(1.0), (1, 1));
    }

    #[test]
    fn rewriting_a_width_changes_only_that_line_and_keeps_the_original() {
        use tehuti_protocol::rewrite_window_width;
        let source = "# game\r\napp_id = 'org.example.Game'\nbuttons = {}\n\n[window]\nopen_fullscreen = false\n  width = 1280 # wide\nheight = 0.5\n[other]\nwidth = 5\n";
        let pixels = rewrite_window_width(source, (2, 3), Some(1920)).unwrap();
        assert_eq!(
            pixels,
            source.replace(
                "  width = 1280 # wide",
                "  width = \"2/3\"  # was 1280 px on 1920 px # wide"
            )
        );
        let decimal = rewrite_window_width("[window]\nwidth = 0.667\n", (2, 3), None).unwrap();
        assert_eq!(decimal, "[window]\nwidth = \"2/3\"  # was 0.667\n");
        assert_eq!(
            rewrite_window_width("[window]\nheight = 0.5\n", (2, 3), None),
            None
        );
        assert_eq!(rewrite_window_width("[other]\nwidth = 5\n", (2, 3), None), None);
    }

    #[test]
    fn window_fullscreen_is_optional_and_boolean() {
        let base = "app_id = 'org.example.Game'\nbuttons = {}\n";
        assert!(!parse_context(base).unwrap().open_fullscreen());
        for enabled in [false, true] {
            let context = parse_context(&format!("{base}[window]\nopen_fullscreen = {enabled}")).unwrap();
            assert_eq!(context.open_fullscreen(), enabled);
        }
        for field in ["open_fullscreen = 'true'", "unknown = true"] {
            assert!(parse_context(&format!("{base}[window]\n{field}")).is_err());
        }
    }

    #[test]
    fn key_hold_ms_is_optional_and_between_one_and_a_thousand() {
        let base = "app_id = 'org.example.Game'\nbuttons = {}\n";
        assert_eq!(parse_context(base).unwrap().key_hold_ms(), None);
        for millis in [1_u32, 40, 120, 1000] {
            let context = parse_context(&format!("key_hold_ms = {millis}\n{base}")).unwrap();
            assert_eq!(context.key_hold_ms(), Some(millis));
        }
        for bad in ["0", "1001", "-5", "'40'", "40.5"] {
            let error = parse_context(&format!("key_hold_ms = {bad}\n{base}"));
            assert!(error.is_err(), "{bad} should be rejected");
        }
        let message = parse_context(&format!("key_hold_ms = 0\n{base}")).unwrap_err();
        assert!(message.contains("key_hold_ms"), "{message}");
    }

    #[test]
    fn a_speech_only_context_needs_no_buttons_table() {
        let context =
            parse_context("app_id = '*'\n[speech]\n'next tab' = { key = 'tab', mods = ['ctrl'] }").unwrap();
        assert_eq!(context.mapped_buttons().count(), 0);
        assert!(context.speech_action("next tab").is_some());
    }

    #[test]
    fn punctuation_keys_parse_as_characters_and_evdev_names() {
        for (spelled, key) in [
            ("=", KeyName::Equal),
            ("equal", KeyName::Equal),
            ("-", KeyName::Minus),
            ("minus", KeyName::Minus),
            ("[", KeyName::LeftBracket),
            ("]", KeyName::RightBracket),
            (";", KeyName::Semicolon),
            ("'", KeyName::Apostrophe),
            (",", KeyName::Comma),
            (".", KeyName::Period),
            ("/", KeyName::Slash),
            ("`", KeyName::Grave),
        ] {
            let context = parse_context(&format!(
                "app_id = '*'\n[buttons]\neast = {{ key = \"{spelled}\", mods = ['ctrl'] }}"
            ))
            .unwrap();
            assert_eq!(
                context.action_for(tehuti_protocol::ButtonName::East),
                Some(tehuti_protocol::Action::Key {
                    key,
                    mods: vec![tehuti_protocol::Modifier::Ctrl]
                })
            );
        }
        let backslash = parse_context("app_id = '*'\n[buttons]\neast = { key = '\\' }").unwrap();
        assert_eq!(
            backslash.key_for(tehuti_protocol::ButtonName::East),
            Some(KeyName::Backslash)
        );
    }

    #[test]
    fn an_unknown_key_error_names_the_key() {
        let error =
            parse_context("app_id = '*'\n[buttons]\neast = { key = 'florp', mods = ['ctrl'] }").unwrap_err();
        assert!(error.contains("florp"), "{error}");
        assert!(!error.contains("untagged"), "{error}");
    }

    #[test]
    fn an_unknown_key_outside_the_mappings_does_not_hide_a_mapping_error() {
        let error = parse_context(
            "app_id = '*'\n[ticker.extra]\nkey = 'florp'\n[buttons]\neast = { key = 'tab', mods = ['hyper'] }",
        )
        .unwrap_err();
        assert!(!error.contains("florp"), "{error}");
    }

    #[test]
    fn capitalised_key_names_mean_the_same_key_in_contexts_and_plugin_actions() {
        for (spelled, key) in [
            ("Tab", KeyName::Tab),
            ("Escape", KeyName::Escape),
            ("Left", KeyName::Left),
            ("PageUp", KeyName::PageUp),
            ("Home", KeyName::Home),
        ] {
            let context = parse_context(&format!(
                "app_id = '*'\n[buttons]\neast = {{ key = '{spelled}' }}"
            ))
            .unwrap();
            assert_eq!(context.key_for(tehuti_protocol::ButtonName::East), Some(key));
            let action: tehuti_protocol::Action =
                serde_json::from_str(&format!(r#"{{"type":"key","key":"{spelled}"}}"#)).unwrap();
            assert_eq!(action, tehuti_protocol::Action::Key { key, mods: vec![] });
        }
        assert!(parse_context("app_id = '*'\n[buttons]\neast = { key = 'TAB' }").is_err());
    }

    #[test]
    fn legacy_favourites_key_still_loads() {
        assert!(parse_context("app_id = '*'\nfavourites = ['reader.desktop']\n[buttons]").is_ok());
        assert!(parse_context("app_id = '*'\nfavorite = ['reader.desktop']\n[buttons]").is_err());
    }

    #[test]
    fn passthrough_ptt_rejects_unsafe_or_invalid_chords() {
        for buttons in [
            "[]",
            "['start']",
            "['south']",
            "['east']",
            "['north']",
            "['west']",
            "['guide', 'select']",
            "['select', 'select']",
            "['unknown']",
        ] {
            assert!(
                parse_context(&format!(
                    "app_id = 'org.example.Emulator'\nbuttons = {{}}\n[pad]\npush_to_talk = {buttons}"
                ))
                .is_err(),
                "{buttons}"
            );
        }
        for buttons in ["['record']", "['select']", "['select', 'left_bumper']"] {
            assert!(
                parse_context(&format!(
                    "app_id = 'org.example.Emulator'\nbuttons = {{}}\n[pad]\npush_to_talk = {buttons}"
                ))
                .is_ok(),
                "{buttons}"
            );
        }
    }

    proptest::proptest! {
        #[test]
        fn pad_passthrough_is_explicit_and_boolean(enabled in proptest::bool::ANY) {
            let base = "app_id = 'org.example.Emulator'\nbuttons = {}\n";
            proptest::prop_assert!(!parse_context(base).unwrap().passthrough());
            let context = parse_context(&format!("{base}[pad]\npassthrough = {enabled}\n")).unwrap();
            proptest::prop_assert_eq!(context.passthrough(), enabled);
            proptest::prop_assert!(parse_context(&format!("{base}[pad]\npassthrough = '{enabled}'\n")).is_err(), "reject string values");
            proptest::prop_assert!(parse_context(&format!("{base}[pad]\nunknown = {enabled}\n")).is_err(), "reject unknown fields");
        }
    }

    #[test]
    fn firefox_context_maps_buttons_and_speech_to_modifier_actions() {
        use tehuti_protocol::{Action, ButtonName, Modifier};
        let context = parse_context(include_str!("../../../dist/contexts/firefox/context.toml")).unwrap();
        assert_eq!(context.app_id(), "firefox");
        for (button, key, mods) in [
            (ButtonName::East, KeyName::Left, vec![Modifier::Alt]),
            (ButtonName::North, KeyName::L, vec![Modifier::Ctrl]),
            (
                ButtonName::LeftBumper,
                KeyName::Tab,
                vec![Modifier::Ctrl, Modifier::Shift],
            ),
            (ButtonName::RightBumper, KeyName::Tab, vec![Modifier::Ctrl]),
        ] {
            assert_eq!(context.action_for(button), Some(Action::Key { key, mods }));
            assert_eq!(
                context.key_for(button),
                None,
                "a chord cannot become an unmodified key"
            );
        }
        for (phrase, key, mods) in [
            ("new tab", KeyName::T, vec![Modifier::Ctrl]),
            ("reload", KeyName::F5, vec![]),
            ("close tab", KeyName::W, vec![Modifier::Ctrl]),
        ] {
            assert_eq!(context.speech_action(phrase), Some(Action::Key { key, mods }));
        }
    }

    #[test]
    fn kitty_context_maps_bumpers_and_tab_speech() {
        use tehuti_protocol::{Action, ButtonName, Modifier};
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../dist/contexts/kitty/context.toml"
        );
        let text = std::fs::read_to_string(path);
        assert!(text.is_ok(), "dist/contexts/kitty/context.toml must exist");
        let context = parse_context(&text.unwrap()).unwrap();
        assert_eq!(context.app_id(), "kitty");
        for (button, key, mods) in [
            (
                ButtonName::LeftBumper,
                KeyName::Tab,
                vec![Modifier::Ctrl, Modifier::Shift],
            ),
            (ButtonName::RightBumper, KeyName::Tab, vec![Modifier::Ctrl]),
        ] {
            assert_eq!(context.action_for(button), Some(Action::Key { key, mods }));
        }
        let ctrl_shift = vec![Modifier::Ctrl, Modifier::Shift];
        for (phrase, key) in [
            ("new tab", KeyName::T),
            ("close tab", KeyName::Q),
            ("next tab", KeyName::Right),
            ("previous tab", KeyName::Left),
            ("new tap", KeyName::T),
            ("close tap", KeyName::Q),
            ("next tap", KeyName::Right),
            ("previous tap", KeyName::Left),
        ] {
            assert_eq!(
                context.speech_action(phrase),
                Some(Action::Key {
                    key,
                    mods: ctrl_shift.clone()
                }),
                "{phrase}"
            );
        }
    }

    #[test]
    fn shipped_contexts_zoom_with_keypad_chords() {
        use tehuti_protocol::{Action, Modifier};
        for (source, mods) in [
            (
                include_str!("../../../dist/contexts/firefox/context.toml"),
                vec![Modifier::Ctrl],
            ),
            (
                include_str!("../../../dist/contexts/kitty/context.toml"),
                vec![Modifier::Ctrl, Modifier::Shift],
            ),
        ] {
            let context = parse_context(source).unwrap();
            for (delta, key) in [(1, KeyName::KeypadAdd), (-1, KeyName::KeypadSubtract)] {
                assert_eq!(
                    context.zoom().step(delta),
                    Some(Action::Key {
                        key,
                        mods: mods.clone()
                    })
                );
            }
        }
    }

    #[test]
    fn key_modifiers_are_optional_and_unknown_modifiers_are_rejected() {
        use tehuti_protocol::{Action, Modifier};
        let chord: Action = serde_json::from_str(r#"{"type":"key","key":"Left","mods":["alt"]}"#).unwrap();
        assert_eq!(
            chord,
            Action::Key {
                key: KeyName::Left,
                mods: vec![Modifier::Alt]
            }
        );
        let plain: Action = serde_json::from_str(r#"{"type":"key","key":"enter"}"#).unwrap();
        assert_eq!(
            plain,
            Action::Key {
                key: KeyName::Enter,
                mods: vec![]
            }
        );
        assert_eq!(
            serde_json::to_value(plain).unwrap(),
            serde_json::json!({"type":"key", "key":"enter"})
        );
        assert!(serde_json::from_str::<Action>(r#"{"type":"key","key":"tab","mods":["hyper"]}"#).is_err());
        assert!(parse_context("app_id = 'test'\n[buttons.east]\nkey = 'Left'\nmods = ['hyper']").is_err());
    }

    proptest! {
        #[test]
        fn arbitrary_configuration_returns_a_result(source in any::<String>()) {
            let _parsed = parse_context(&source);
        }

        #[test]
        fn every_named_key_parses(key in prop::sample::select(vec![
            ("enter", KeyName::Enter), ("escape", KeyName::Escape),
            ("space", KeyName::Space), ("tab", KeyName::Tab),
            ("backspace", KeyName::Backspace), ("up", KeyName::Up),
            ("down", KeyName::Down), ("left", KeyName::Left), ("right", KeyName::Right),
        ])) {
            let context = parse_context(&format!("app_id = 'test'\n[buttons.east]\nkey = '{}'", key.0)).unwrap();
            prop_assert_eq!(context.key_for(tehuti_protocol::ButtonName::East).unwrap(), key.1);
        }

        /// Whisper capitalises and punctuates between words as well as at the end.
        #[test]
        fn whisper_punctuation_and_case_do_not_block_a_phrase(
            words in prop::collection::vec("[a-z]{1,8}", 1..5),
            separators in prop::collection::vec(prop::sample::select(vec![" ", ". ", ", ", "! ", "? ", " - ", "  "]), 4),
            ending in prop::sample::select(vec!["", ".", "!", "?", "...", " ."]),
        ) {
            let mapped = words.join(" ");
            let mut spoken = String::new();
            let leading = core::iter::once("").chain(separators.iter().copied());
            for (separator, word) in leading.zip(&words) {
                spoken.push_str(separator);
                let mut letters = word.chars();
                if let Some(first) = letters.next() {
                    spoken.extend(first.to_uppercase());
                    spoken.extend(letters);
                }
            }
            spoken.push_str(ending);
            let context = parse_context(&format!("app_id = 'test'\n[buttons]\n[speech]\n\"{mapped}\" = {{ key = 'enter' }}")).unwrap();
            prop_assert!(context.speech_action(&format!(" {spoken}")).is_some(), "{spoken:?} should match {mapped:?}");
        }
    }

    /// Literal digit and word pairs, including both ends of the folded range.
    fn number() -> impl Strategy<Value = (u8, &'static str)> {
        prop::sample::select(vec![
            (0, "zero"),
            (1, "one"),
            (3, "three"),
            (7, "seven"),
            (12, "twelve"),
            (20, "twenty"),
        ])
    }

    fn speech_source(phrases: &[(&str, &str)]) -> String {
        use core::fmt::Write as _;
        let mut source = String::from("app_id = 'test'\n[buttons]\n[speech]\n");
        for (phrase, key) in phrases {
            writeln!(source, "{phrase:?} = {{ key = '{key}' }}").unwrap();
        }
        source
    }

    fn speech_context(phrases: &[(&str, &str)]) -> tehuti_protocol::Context {
        parse_context(&speech_source(phrases)).unwrap()
    }

    proptest! {
        /// Law 1: a digit and its number word are the same token, both ways.
        #[test]
        fn digits_and_number_words_are_one_token(
            (number, spelled_number) in number(),
            word in "[a-z]{3,8}",
            hyphen in proptest::bool::ANY,
        ) {
            let separator = if hyphen { "-" } else { " " };
            let worded = speech_context(&[(&format!("{word} {spelled_number}."), "enter")]);
            prop_assert!(worded.speech_action(&format!("{word}{separator}{number}")).is_some(), "no match");
            prop_assert!(worded.speech_action(&format!("{word}{number}")).is_some(), "glued digit");
            let digits = speech_context(&[(&format!("{word} {number}"), "enter")]);
            prop_assert!(digits.speech_action(&format!("{}{separator}{}", word.to_uppercase(), spelled_number)).is_some(), "no match");
        }

        /// Law 2: a hyphen is a word break or nothing.
        #[test]
        fn a_hyphen_is_a_break_or_nothing(first in "[a-z]{2,6}", second in "[a-z]{2,6}") {
            let joined = speech_context(&[(&format!("{first}{second}"), "enter")]);
            prop_assert!(joined.speech_action(&format!("{first}-{second}")).is_some(), "no match");
            let spaced = speech_context(&[(&format!("{first} {second}"), "enter")]);
            for spoken in [format!("{first}-{second}"), format!("{first}{second}"), format!("{first} {second}.")] {
                prop_assert!(spaced.speech_action(&spoken).is_some(), "{spoken:?}");
            }
        }

        /// Law 3: a plain plural or singular of the last word matches.
        #[test]
        fn plural_or_singular_of_the_last_word_matches(word in "[a-z]{3,8}") {
            let singular = word.trim_end_matches('s').to_owned();
            prop_assume!(singular.len() >= 4);
            let one = speech_context(&[(&format!("{singular}."), "enter")]);
            prop_assert!(one.speech_action(&format!("{singular}s")).is_some(), "no match");
            let many = speech_context(&[(&format!("Go {singular}s"), "enter")]);
            prop_assert!(many.speech_action(&format!("go {singular}")).is_some(), "no match");
        }

        /// Law 4: exact matches always win over every variant, and the
        /// variants never change what an already-matching transcript maps to.
        #[test]
        fn exact_matches_always_win(
            words in prop::collection::btree_set("[a-z]{2,5}( [a-z0-9]{1,5})?", 1..6),
        ) {
            const KEYS: [&str; 6] = ["enter", "tab", "escape", "space", "up", "down"];
            let phrases: Vec<_> = words.iter().map(String::as_str).zip(KEYS).collect();
            let Ok(context) = parse_context(&speech_source(&phrases)) else {
                return Ok(());
            };
            for (phrase, key) in &phrases {
                let expected = speech_context(&[(phrase, key)]).speech_action(phrase);
                prop_assert_eq!(context.speech_action(phrase), expected, "{:?}", phrase);
            }
        }

        /// Law 5: distinct phrases that fold alike still load, keep their exact
        /// forms, lose the shared folded form and are named in one warning.
        #[test]
        fn phrases_that_fold_alike_load_with_a_warning((number, spelled_number) in number(), word in "[a-z]{3,8}") {
            let spelled = format!("{word}-{spelled_number}");
            let digits = format!("{word} {number}");
            let context = speech_context(&[(&digits, "enter"), (&spelled, "tab")]);
            let warnings = context.warnings();
            prop_assert_eq!(warnings.len(), 1);
            prop_assert!(warnings[0].contains(&format!("{digits:?}")) && warnings[0].contains(&format!("{spelled:?}")), "{}", warnings[0]);
            prop_assert_ne!(context.speech_action(&digits), context.speech_action(&spelled));
            prop_assert!(context.speech_action(&digits).is_some(), "exact digits");
            prop_assert!(context.speech_action(&spelled).is_some(), "exact spelled");
            prop_assert!(context.speech_action(&format!("{word}{number}")).is_none(), "folded form skipped");
        }
    }

    #[test]
    fn fold_warnings_are_not_skipped_phrases() {
        let context = speech_context(&[("Ab part", "enter"), ("Abpart", "tab")]);
        assert_eq!(context.warnings().len(), 1);
        let empty: &[String] = &[];
        assert_eq!(context.skipped_phrases(), empty);
    }

    #[test]
    fn a_malformed_entry_still_fails_the_whole_file() {
        let source =
            "app_id = 'foot'\n[buttons]\n[speech]\n'Go' = { key = 'enter' }\n'Bad' = { key = 'nope' }";
        assert!(parse_context(source).is_err());
    }

    #[test]
    fn a_context_that_loaded_before_folding_still_loads() {
        let context = speech_context(&[("Ab part", "enter"), ("Abpart", "tab"), ("Bay 12", "space")]);
        assert_eq!(context.warnings().len(), 1, "{:?}", context.warnings());
        assert!(context.speech_action("a b part").is_none());
        assert!(context.speech_action("bay12").is_some());
        assert!(context.speech_action("Bay twelve").is_some());
        let empty: &[String] = &[];
        assert_eq!(speech_context(&[("Go", "enter")]).warnings(), empty);
    }

    #[test]
    fn short_plurals_do_not_fold() {
        for (phrase, spoken) in [
            ("it", "its"),
            ("its", "it"),
            ("i", "is"),
            ("is", "i"),
            ("bu", "bus"),
            ("bus", "bu"),
            ("pas", "pass"),
            ("pass", "pas"),
        ] {
            assert_eq!(
                speech_context(&[(phrase, "enter")]).speech_action(spoken),
                None,
                "{spoken:?} for {phrase:?}"
            );
        }
        assert!(
            speech_context(&[("Rope", "enter")])
                .speech_action("ropes")
                .is_some()
        );
    }

    #[test]
    fn plurals_apply_to_a_long_last_word_only() {
        for (phrase, spoken) in [
            ("open a", "open as"),
            ("open as", "open a"),
            ("turn it", "turn its"),
            ("turn its", "turn it"),
            ("go up", "go ups"),
            ("go ups", "go up"),
        ] {
            assert_eq!(
                speech_context(&[(phrase, "enter")]).speech_action(spoken),
                None,
                "{spoken:?} for {phrase:?}"
            );
        }
        assert!(
            speech_context(&[("Open rope", "enter")])
                .speech_action("open ropes")
                .is_some()
        );
        assert!(
            speech_context(&[("Open ropes", "enter")])
                .speech_action("open rope")
                .is_some()
        );
    }

    #[test]
    fn homophones_of_numbers_do_not_match() {
        for (phrase, spoken) in [
            ("one", "on"),
            ("two", "to"),
            ("four", "for"),
            ("eight", "ate"),
            ("zero", "oh"),
        ] {
            for (mapped, heard) in [(phrase, spoken), (spoken, phrase)] {
                assert_eq!(
                    speech_context(&[(mapped, "enter")]).speech_action(heard),
                    None,
                    "{heard:?} for {mapped:?}"
                );
            }
        }
    }

    #[test]
    fn leading_zeros_do_not_fold() {
        let context = speech_context(&[("Bay five", "enter"), ("Bay zero", "tab")]);
        assert_eq!(context.speech_action("bay 05"), None);
        assert!(context.speech_action("bay 0").is_some());
        assert!(context.speech_action("bay0").is_some());
    }

    #[test]
    fn plural_yields_to_an_exact_phrase() {
        let context = speech_context(&[("Wing", "enter"), ("Wings", "tab"), ("Plank", "space")]);
        assert_ne!(context.speech_action("wings"), context.speech_action("wing"));
        assert_eq!(context.speech_action("planks"), context.speech_action("plank"));
        let joined = speech_context(&[("Full screen", "enter")]);
        for spoken in ["full-screen", "fullscreen", "Full screen."] {
            assert!(joined.speech_action(spoken).is_some(), "{spoken:?}");
        }
        let hyphen = speech_context(&[("Lookpoint", "enter")]);
        assert!(hyphen.speech_action("look-points").is_some());
    }

    #[test]
    fn transcript_with_inner_punctuation_matches() {
        let context =
            parse_context("app_id = 'foot'\n[buttons]\n[speech]\n\"Front center.\" = { key = 'enter' }")
                .unwrap();
        assert!(context.speech_action("Front. Center.").is_some());
        assert!(context.speech_action("Front centre.").is_none());
        assert!(context.speech_action("Don't.").is_none());
    }

    #[test]
    fn speech_phrases_that_normalize_alike_drop_the_later_one_and_warn() {
        let context = parse_context(
            "app_id = 'foot'\n[buttons]\n[speech]\n\"Hello\" = { key = 'enter' }\n\"hello.\" = { key = 'tab' }\n\"Other\" = { key = 'space' }",
        )
        .unwrap();
        assert_eq!(
            context.skipped_phrases().len(),
            1,
            "{:?}",
            context.skipped_phrases()
        );
        assert!(
            context.skipped_phrases()[0].contains("\"hello.\"")
                && context.skipped_phrases()[0].contains("\"Hello\""),
            "{:?}",
            context.skipped_phrases()
        );
        assert!(
            context.skipped_phrases()[0].contains("normalize to \"hello\""),
            "{:?}",
            context.skipped_phrases()
        );
        assert!(context.speech_action("Other").is_some());
        let first =
            parse_context("app_id = 'foot'\n[buttons]\n[speech]\n\"Hello\" = { key = 'enter' }").unwrap();
        assert_eq!(context.speech_action("hello"), first.speech_action("hello"));
    }

    #[test]
    fn the_phrase_written_first_wins_whatever_its_alphabetical_order() {
        let context = parse_context(
            "app_id = 'foot'\n[buttons]\n[speech]\n\"zed.\" = { key = 'enter' }\n\"Zed\" = { key = 'tab' }",
        )
        .unwrap();
        assert_eq!(context.skipped_phrases().len(), 1);
        assert!(
            context.skipped_phrases()[0].starts_with("speech phrase \"Zed\" skipped"),
            "{:?}",
            context.skipped_phrases()
        );
        let first =
            parse_context("app_id = 'foot'\n[buttons]\n[speech]\n\"zed.\" = { key = 'enter' }").unwrap();
        assert_eq!(context.speech_action("zed"), first.speech_action("zed"));
    }

    #[test]
    fn speech_phrases_that_normalize_to_nothing_are_dropped_with_a_warning() {
        for phrase in ["", "...", " ' ", "\u{2014}\u{ff01}"] {
            let source = format!(
                "app_id = 'foot'\n[buttons]\n[speech]\n{phrase:?} = {{ key = 'enter' }}\n'Go' = {{ key = 'tab' }}"
            );
            let context = parse_context(&source).unwrap();
            assert_eq!(
                context.skipped_phrases().len(),
                1,
                "{phrase:?}: {:?}",
                context.skipped_phrases()
            );
            assert!(context.skipped_phrases()[0].contains("no words"), "{phrase:?}");
            assert!(context.speech_action("Go").is_some());
        }
    }

    #[test]
    fn empty_transcript_never_matches() {
        let context =
            parse_context("app_id = 'foot'\n[buttons]\n[speech]\n\"go\" = { key = 'enter' }").unwrap();
        for spoken in ["", "  ", "...", "\u{3002}"] {
            assert!(context.speech_action(spoken).is_none(), "{spoken:?}");
        }
    }

    #[test]
    fn unicode_apostrophes_and_punctuation_fold() {
        let context = parse_context(
            "app_id = 'foot'\n[buttons]\n[speech]\n\"don't stop\" = { key = 'enter' }\n\"caf\u{e9} ol\u{e9}\" = { key = 'tab' }",
        )
        .unwrap();
        assert!(context.speech_action("Don\u{2019}t stop.").is_some());
        assert!(
            context
                .speech_action("don\u{2bc}t \u{201c}stop\u{201d}")
                .is_some()
        );
        assert!(
            context
                .speech_action("\u{bf}Caf\u{e9}\u{2014}ol\u{e9}!")
                .is_some()
        );
        assert!(context.speech_action("dont stop").is_none());
    }

    #[test]
    fn decomposed_accents_match_composed_ones() {
        let context =
            parse_context("app_id = 'foot'\n[buttons]\n[speech]\n\"caf\u{e9}\" = { key = 'enter' }").unwrap();
        assert!(context.speech_action("Cafe\u{301}.").is_some());
        assert!(context.speech_action("cafe").is_none());
        assert_eq!(tehuti_protocol::normalize_phrase("cafe\u{301}"), "caf\u{e9}");
    }

    /// Lowercasing "J\u{30c}" yields "j\u{30c}", which only composes to "\u{1f0}" if NFC runs last.
    #[test]
    fn nfc_applies_after_lowercasing() {
        let context =
            parse_context("app_id = 'foot'\n[buttons]\n[speech]\n\"\u{1f0}\" = { key = 'enter' }").unwrap();
        assert!(context.speech_action("J\u{30c}").is_some());
        let doubled = parse_context(
            "app_id = 'foot'\n[buttons]\n[speech]\n\"\u{1f0}\" = { key = 'enter' }\n\"J\u{30c}\" = { key = 'tab' }",
        )
        .unwrap();
        assert!(
            doubled.skipped_phrases()[0].contains("normalize to"),
            "{:?}",
            doubled.skipped_phrases()
        );
    }

    #[test]
    fn text_rejects_nul_at_construction_and_deserialization() {
        assert!(tehuti_protocol::Text::new("a\0b".into()).is_err());
        let source = r#"app_id = 'test'
[buttons.east]
text = "a\u0000b"
"#;
        assert!(parse_context(source).is_err());
        assert!(parse_context(&source.replace("\\u0000", "\\u0001")).is_ok());
        assert_eq!(tehuti_protocol::Text::new("🦀".into()).unwrap().as_str(), "🦀");
    }

    #[test]
    fn context_can_request_a_secret_by_reference() {
        let context = parse_context(
            "app_id = 'browser'\n[buttons.east]\nsecret = { entry = 'password-store/browser' }\n",
        )
        .unwrap();

        assert!(context.key_for(tehuti_protocol::ButtonName::East).is_none());
        assert_eq!(
            context.action_for(tehuti_protocol::ButtonName::East),
            Some(tehuti_protocol::Action::SecretRequest {
                reference: tehuti_protocol::SecretReference {
                    entry: "password-store/browser".into()
                }
            }),
        );
    }

    #[test]
    fn malformed_contexts_are_rejected() {
        for source in [
            "app_id = ''\n[buttons]",
            "app_id = '  '\n[buttons]",
            "app_id = 'test'\n[buttons.unknown]\nkey = 'enter'",
            "app_id = 'test'\n[buttons.east]\nkey = 'unknown'",
            "app_id = 'test'\nextra = true\n[buttons]",
            "app_id = 'test'\n[buttons.east]\nkey = 'enter'\ntext = 'secret'",
            "app_id = 'test'\n[buttons.east]\ntext = '\0'",
            "not toml",
        ] {
            assert!(
                parse_context(source).is_err(),
                "invalid input must fail: {source}"
            );
        }
    }

    #[test]
    fn keyboard_options_reject_unknown_modes_buttons_and_fields() {
        for setting in [
            "on_text_field = 'always'",
            "button = 'unknown'",
            "button = 'guide'",
            "button = 'record'",
            "popup = true",
        ] {
            assert!(
                tehuti_protocol::parse_context(&format!(
                    "app_id = 'editor'\n[buttons]\n[keyboard]\n{setting}"
                ))
                .is_err()
            );
        }
    }

    #[test]
    fn hold_is_an_opt_in_boolean_on_plain_button_keys() {
        use tehuti_protocol::{Action, ButtonName};
        let context = parse_context(
            "app_id = 'org.example.Game'\n[buttons]\nsouth = { key = 'x', hold = true }\neast = { key = 'z', hold = false }\nnorth = { key = 'enter' }",
        )
        .unwrap();
        assert_eq!(context.held_key_for(ButtonName::South), Some(KeyName::X));
        for button in [ButtonName::East, ButtonName::North, ButtonName::West] {
            assert_eq!(context.held_key_for(button), None, "{button:?}");
        }
        assert_eq!(
            context.action_for(ButtonName::East),
            Some(Action::Key {
                key: KeyName::Z,
                mods: Vec::new()
            })
        );
    }

    #[test]
    fn hold_rejects_mods_phrases_and_non_boolean_values() {
        for source in [
            "[buttons]\nsouth = { key = 'x', hold = true, mods = ['ctrl'] }",
            "[buttons]\nsouth = { key = 'x', hold = 'yes' }",
            "[buttons]\nsouth = { text = 'x', hold = true }",
            "[buttons]\n[speech]\n'jump' = { key = 'x', hold = true }",
        ] {
            assert!(
                parse_context(&format!("app_id = 'org.example.Game'\n{source}")).is_err(),
                "{source}"
            );
        }
    }

    #[test]
    fn a_speech_icon_is_optional_and_keeps_the_action() {
        use tehuti_protocol::{Action, Modifier};
        let context = parse_context(
            "app_id = 'org.example.Game'\n[buttons]\n[speech]\n\"Lagre spillet.\" = { key = 'f1', mods = ['shift'], icon = '\u{1f4be}' }\n\"Pause.\" = { key = 'p', mods = ['ctrl'] }",
        )
        .unwrap();
        assert_eq!(
            context.speech_action("lagre spillet"),
            Some(Action::Key {
                key: KeyName::F1,
                mods: vec![Modifier::Shift]
            })
        );
        let mut mappings: Vec<_> = context
            .speech_mappings()
            .map(|mapping| (mapping.phrase, mapping.icon))
            .collect();
        mappings.sort_unstable();
        assert_eq!(
            mappings,
            [("Lagre spillet.", Some("\u{1f4be}")), ("Pause.", None)],
            "phrases keep the file's spelling"
        );
    }

    #[test]
    fn a_speech_entry_rejects_unknown_fields_and_bad_icons_beside_an_icon() {
        for entry in [
            "{ key = 'enter', icon = 'x', extra = 1 }",
            "{ icon = 'x' }",
            "{ key = 'enter', icon = 1 }",
            "{ key = 'enter', icon = '\0' }",
            "{ key = 'enter', hold = true, icon = 'x' }",
        ] {
            assert!(
                parse_context(&format!("app_id = 'test'\n[buttons]\n[speech]\n'go' = {entry}")).is_err(),
                "{entry}"
            );
        }
    }

    #[test]
    fn ticker_options_are_optional_and_strict() {
        use tehuti_protocol::{TickerConfig, TickerSpeech};
        let base = "app_id = 'test'\n[buttons]\n";
        assert_eq!(parse_context(base).unwrap().ticker(), &TickerConfig::default());
        let context = parse_context(&format!("{base}[ticker]\nenabled = true\nspeech = 'icons'")).unwrap();
        assert_eq!(
            context.ticker(),
            &TickerConfig {
                enabled: Some(true),
                speech: Some(TickerSpeech::Icons),
                ..TickerConfig::default()
            }
        );
        for setting in ["enabled = 'yes'", "speech = 'some'", "speed = 2"] {
            assert!(
                parse_context(&format!("{base}[ticker]\n{setting}")).is_err(),
                "{setting}"
            );
        }
    }

    #[test]
    fn ticker_names_parse_and_look_up_keys_and_chords() {
        use tehuti_protocol::{KeyName, Modifier};
        let context = parse_context(
            "app_id = 'test'\n[buttons]\n[ticker.names]\nenter = 'Jump'\n'shift+ctrl+s' = 'Save'\nEscape = 'Pause'",
        )
        .unwrap();
        assert_eq!(context.ticker_name(KeyName::Enter, &[]), Some("Jump"));
        assert_eq!(context.ticker_name(KeyName::Escape, &[]), Some("Pause"));
        assert_eq!(
            context.ticker_name(KeyName::S, &[Modifier::Ctrl, Modifier::Shift]),
            Some("Save")
        );
        assert_eq!(context.ticker_name(KeyName::S, &[Modifier::Ctrl]), None);
        assert_eq!(context.ticker_name(KeyName::Up, &[]), None);
        let none = parse_context("app_id = 'test'\n[buttons]\n").unwrap();
        assert_eq!(none.ticker_name(KeyName::Enter, &[]), None);
    }

    #[test]
    fn ticker_buttons_parse_and_unknown_names_are_kept_for_warnings() {
        use tehuti_protocol::ButtonName;
        let context = parse_context(
            "app_id = 'test'\n[buttons]\n[ticker.buttons]\nsouth = 'Primary'\nleft_bumper = 'Wings'\nturbo = 'X'\nguide = 'Y'",
        )
        .unwrap();
        assert_eq!(context.ticker_button(ButtonName::South), Some("Primary"));
        assert_eq!(context.ticker_button(ButtonName::LeftBumper), Some("Wings"));
        assert_eq!(context.ticker_button(ButtonName::East), None);
        assert_eq!(context.unknown_ticker_buttons(), ["guide", "turbo"]);
        let bad = "app_id = 'test'\n[buttons]\n[ticker.buttons]\nsouth = ' '";
        assert!(parse_context(bad).is_err());
    }

    #[test]
    fn ticker_names_reject_bad_input() {
        let long = "x".repeat(25);
        let maximum_length = "x".repeat(24);
        let base = "app_id = 'test'\n[buttons]\n[ticker.names]\n";
        assert!(parse_context(&format!("{base}enter = '{maximum_length}'")).is_ok());
        for bad in [
            "enter = ''".to_owned(),
            "enter = '   '".to_owned(),
            "enter = ' Jump'".to_owned(),
            format!("enter = '{long}'"),
            "enter = \"a\\nb\"".to_owned(),
            "banana = 'Jump'".to_owned(),
            "'hyper+s' = 'Save'".to_owned(),
            "'ctrl+' = 'Save'".to_owned(),
            "enter = 3".to_owned(),
            "enter = 'A'\n'Enter' = 'B'".to_owned(),
        ] {
            assert!(parse_context(&format!("{base}{bad}")).is_err(), "{bad}");
        }
        let control_error = parse_context(&format!("{base}enter = \"a\\nb\"")).unwrap_err();
        assert!(control_error.contains("control characters"), "{control_error}");
        let error = parse_context(&format!("{base}banana = 'Jump'")).unwrap_err();
        assert!(error.contains("banana"), "{error}");
    }

    #[test]
    fn a_button_or_phrase_can_toggle_the_ticker() {
        use tehuti_protocol::{Action, ButtonName};
        let context = parse_context(
            "app_id = 'test'\n[buttons]\nright_stick = { ticker = 'toggle' }\n[speech]\n'ticker' = { ticker = 'toggle' }",
        )
        .unwrap();
        assert_eq!(
            context.action_for(ButtonName::RightStick),
            Some(Action::ToggleTicker)
        );
        assert_eq!(context.speech_action("Ticker."), Some(Action::ToggleTicker));
        assert!(parse_context("app_id = 'test'\n[buttons]\neast = { ticker = 'show' }").is_err());
    }

    #[test]
    fn paddle_names_load_in_buttons_and_push_to_talk() {
        for num in 1..=4 {
            assert!(
                parse_context(&format!(
                    "app_id = 'test'\n[buttons]\npaddle_{num} = {{ key = 'tab' }}"
                ))
                .is_ok(),
                "buttons paddle_{num}"
            );
            assert!(
                parse_context(&format!(
                    "app_id = 'test'\nbuttons = {{}}\n[pad]\npush_to_talk = ['paddle_{num}']"
                ))
                .is_ok(),
                "push_to_talk paddle_{num}"
            );
        }
    }

    #[test]
    fn a_context_may_name_its_windows() {
        let context = parse_context("app_id = 'mgba-qt'\nlabel = ' mGBA '\nbuttons = {}").unwrap();
        assert_eq!(context.label(), Some("mGBA"));
        let unlabelled = parse_context("app_id = 'mgba-qt'\nbuttons = {}").unwrap();
        assert_eq!(unlabelled.label(), None);
        assert!(parse_context("app_id = 'mgba-qt'\nlabel = '  '\nbuttons = {}").is_err());
        assert!(parse_context("app_id = 'mgba-qt'\nlabel = \"a\\u0000b\"\nbuttons = {}").is_err());
        assert!(parse_context("app_id = 'mgba-qt'\nlabel = 3\nbuttons = {}").is_err());
    }

    #[test]
    fn sequence_mappings_validate_bounds_and_unknown_fields() {
        use tehuti_protocol::{Action, ButtonName, MAX_SEQUENCE_STEPS, Modifier, SequenceStep, Text};
        let context = parse_context(
            "app_id = 'test'\n\
             [buttons]\n\
             right_bumper = { sequence = [{ key = 'b', mods = ['ctrl'] }, { key = 'n' }] }\n\
             [speech]\n\
             'Split right' = { sequence = [{ key = 'b', mods = ['ctrl'] }, { text = '%' }] }\n",
        )
        .unwrap();
        assert_eq!(
            context.action_for(ButtonName::RightBumper),
            Some(Action::Sequence {
                steps: vec![
                    SequenceStep::Key {
                        key: KeyName::B,
                        mods: vec![Modifier::Ctrl],
                    },
                    SequenceStep::Key {
                        key: KeyName::N,
                        mods: vec![],
                    },
                ]
                .try_into()
                .unwrap(),
            })
        );
        assert_eq!(
            context.speech_action("split right"),
            Some(Action::Sequence {
                steps: vec![
                    SequenceStep::Key {
                        key: KeyName::B,
                        mods: vec![Modifier::Ctrl],
                    },
                    SequenceStep::Text {
                        text: Text::new("%".into()).unwrap(),
                    },
                ]
                .try_into()
                .unwrap(),
            })
        );
        assert_eq!(context.key_for(ButtonName::RightBumper), None);
        assert_eq!(context.held_key_for(ButtonName::RightBumper), None);

        let empty = parse_context("app_id = 'test'\n[buttons]\neast = { sequence = [] }");
        assert!(empty.is_err(), "empty sequence must fail");

        let too_many = vec!["{ key = 'a' }"; MAX_SEQUENCE_STEPS.saturating_add(1)].join(", ");
        let over_limit = parse_context(&format!(
            "app_id = 'test'\n[buttons]\neast = {{ sequence = [{too_many}] }}"
        ));
        assert!(over_limit.is_err(), "over-long sequence must fail");

        let bad_key = parse_context("app_id = 'test'\n[buttons]\neast = { sequence = [{ key = 'florp' }] }")
            .unwrap_err();
        assert!(bad_key.contains("florp"), "{bad_key}");

        let bad_hold =
            parse_context("app_id = 'test'\n[buttons]\neast = { sequence = [{ key = 'b', hold = true }] }");
        assert!(bad_hold.is_err(), "hold is not valid inside a sequence step");
    }

    #[test]
    fn number_slots_expand_text_without_changing_sequence_steps() {
        use tehuti_protocol::{Action, Text};
        let context = parse_context(
            "app_id = 'test'\n[speech]\n'Window <number>' = { sequence = [{ key = 'b', mods = ['ctrl'] }, { text = '{number}' }] }\n'Count <number>' = { text = 'count {number}' }\n'Window three' = { text = 'exact' }",
        ).unwrap();
        for (heard, expected) in [
            ("window zero", "0"),
            ("Window 9!", "9"),
            ("window twenty", "20"),
            ("window 42", "42"),
            ("window 4294967295", "4294967295"),
        ] {
            assert_eq!(
                context.mapped_speech_action(heard),
                Some(tmux_text_chord(expected)),
                "{heard}"
            );
        }
        assert_eq!(
            context.mapped_speech_action("window three"),
            Some(Action::Text {
                text: Text::new("exact".into()).unwrap()
            })
        );
        assert_eq!(
            context.mapped_speech_action("count seven"),
            Some(Action::Text {
                text: Text::new("count 7".into()).unwrap()
            })
        );
        for heard in [
            "window",
            "window <number>",
            "window -1",
            "window 1.5",
            "window three panes",
            "window 4294967296",
        ] {
            assert_eq!(context.mapped_speech_action(heard), None, "{heard}");
        }
        for mapping in [
            "{ key = 'a' }",
            "{ sequence = [{ text = 'literal' }] }",
            "{ sequence = [{ number = true }] }",
            "{ sequence = [{ key = 'a', number = true }] }",
        ] {
            assert!(
                parse_context(&format!(
                    "app_id = 'test'\n[speech]\n'Window <number>' = {mapping}"
                ))
                .is_err()
            );
        }
    }

    fn tmux_key_chord(key: KeyName) -> tehuti_protocol::Action {
        use tehuti_protocol::{Action, Modifier, SequenceStep};
        Action::Sequence {
            steps: vec![
                SequenceStep::Key {
                    key: KeyName::B,
                    mods: vec![Modifier::Ctrl],
                },
                SequenceStep::Key { key, mods: vec![] },
            ]
            .try_into()
            .unwrap(),
        }
    }

    fn tmux_text_chord(text: &str) -> tehuti_protocol::Action {
        use tehuti_protocol::{Action, Modifier, SequenceStep, Text};
        Action::Sequence {
            steps: vec![
                SequenceStep::Key {
                    key: KeyName::B,
                    mods: vec![Modifier::Ctrl],
                },
                SequenceStep::Text {
                    text: Text::new(text.into()).unwrap(),
                },
            ]
            .try_into()
            .unwrap(),
        }
    }

    #[test]
    fn tmux_context_maps_pad_steps() {
        use tehuti_protocol::ButtonName;
        let context = parse_context(include_str!("../../../examples/tmux/context.toml")).unwrap();
        assert_eq!(context.app_id(), "tmux");
        assert_eq!(context.keyboard().terminal, Some(true));
        assert!(context.warnings().is_empty(), "{:?}", context.warnings());
        assert!(
            context.skipped_phrases().is_empty(),
            "{:?}",
            context.skipped_phrases()
        );
        assert_eq!(
            context.action_for(ButtonName::North),
            None,
            "North stays free for the terminal on-screen keyboard"
        );
        for (button, expected) in [
            (ButtonName::LeftBumper, tmux_key_chord(KeyName::P)),
            (ButtonName::RightBumper, tmux_key_chord(KeyName::N)),
            (ButtonName::DpadUp, tmux_key_chord(KeyName::Up)),
            (ButtonName::DpadDown, tmux_key_chord(KeyName::Down)),
            (ButtonName::DpadLeft, tmux_key_chord(KeyName::Left)),
            (ButtonName::DpadRight, tmux_key_chord(KeyName::Right)),
            (ButtonName::West, tmux_key_chord(KeyName::Space)),
        ] {
            assert_eq!(context.action_for(button), Some(expected), "{button:?}");
        }
    }

    #[test]
    fn tmux_context_maps_voice_destinations_and_terminal_clipboard() {
        use tehuti_protocol::{Action, Modifier};
        let context = parse_context(include_str!("../../../examples/tmux/context.toml")).unwrap();
        for (phrase, expected) in [
            ("Split right", tmux_text_chord("%")),
            ("Split below", tmux_text_chord("\"")),
            ("Window three", tmux_text_chord("3")),
            ("window 3", tmux_text_chord("3")),
            ("Zoom pane", tmux_key_chord(KeyName::Z)),
            ("Detach", tmux_key_chord(KeyName::D)),
            ("New window", tmux_key_chord(KeyName::C)),
            ("Copy mode", tmux_text_chord("[")),
            ("Paste buffer", tmux_text_chord("]")),
            (
                "Copy",
                Action::Key {
                    key: KeyName::C,
                    mods: vec![Modifier::Ctrl, Modifier::Shift],
                },
            ),
            (
                "Paste",
                Action::Key {
                    key: KeyName::V,
                    mods: vec![Modifier::Ctrl, Modifier::Shift],
                },
            ),
        ] {
            assert_eq!(context.speech_action(phrase), Some(expected), "{phrase}");
        }
    }
}

#[cfg(test)]
mod title_patterns {

    #[test]
    fn title_patterns_treat_only_stars_as_special_and_match_the_whole_title() {
        for (pattern, title, matches) in [
            ("* - Nvim", "a.md (~/docs) - Nvim", true),
            ("* - Nvim", " - Nvim", true),
            ("* - Nvim", "a.md (~/docs) - nvim", false),
            ("a*b*c", "abc", true),
            ("a*b*c", "aβbδc", true),
            ("a*b*c", "zabc", false),
            ("a*b*c", "abcz", false),
            ("a*a", "a", false),
            ("**", "", true),
            ("*[x]?.\\*", "prefix[x]?.\\suffix", true),
            ("*[x]?.*", "prefixxA.suffix", false),
        ] {
            let source = format!("app_id = 'console'\ntitle = '{pattern}'\n[buttons]");
            let context = tehuti_protocol::parse_context(&source).unwrap();
            assert_eq!(
                context.title_match().priority(title).is_some(),
                matches,
                "{pattern:?}, {title:?}"
            );
        }
    }
}
