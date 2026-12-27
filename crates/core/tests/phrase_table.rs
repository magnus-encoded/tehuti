#![cfg(test)]

use tehuti_core::phrases::command_listing;
use tehuti_protocol::{Action, Text, parse_context};

#[test]
fn phrase_table_entry_has_name_phrases_match_kind_reserved_flag_and_surface() {
    let listing = command_listing();
    let mut names = std::collections::HashSet::new();
    for line in listing.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let [name, phrases, kind, reserved, surface] = fields[..] else {
            panic!("missing field in {line}");
        };
        assert!(names.insert(name), "duplicate command {name}");
        assert!(
            name.split('_')
                .all(|word| !word.is_empty() && word.bytes().all(|letter| letter.is_ascii_lowercase())),
            "{name}"
        );
        assert!(!phrases.is_empty(), "{line}");
        assert!(
            matches!(
                kind,
                "whole phrase" | "fixed words then tail" | "name then fixed words"
            ),
            "{line}"
        );
        assert!(matches!(reserved, "yes" | "no"), "{line}");
        assert!(
            matches!(
                surface,
                "system menu entry" | "settings title" | "command overlay" | "nowhere"
            ),
            "{line}"
        );
    }
    for line in [
        "close_window\tclose\twhole phrase\tno\tcommand overlay",
        "start_recording\tstart recording\twhole phrase\tyes\tsystem menu entry",
        "stop_recording\tstop recording\twhole phrase\tyes\tsystem menu entry",
        "scratch_that\tscratch that\twhole phrase\tyes\tcommand overlay",
        "pop_the_hood\tpop the hood, up the hood, open settings, settings\twhole phrase\tyes\tcommand overlay",
        "input_off\t<name> off\tname then fixed words\tno\tsettings title",
        "work_on\twork on\tfixed words then tail\tyes\tnowhere",
        "invoke\tinvoke\tfixed words then tail\tyes\tnowhere",
    ] {
        assert!(listing.lines().any(|row| row == line), "missing {line}");
    }
}

const OWNED_PHRASES: &[&str] = &[
    "close",
    "tab left",
    "tab right",
    "scratch that",
    "open",
    "åpne (Norwegian)",
    "work on",
    "work",
    "new",
    "start recording",
    "stop recording",
    "keyboard",
    "mouse mode",
    "width",
    "height",
    "volume",
    "pop the hood",
    "<name> on",
    "<name> off",
    "invoke",
    "type",
    "save this as",
    "screenshot",
    "screenshot window",
    "configure microphone",
    "configure",
    "what can i say",
    "birds of a feather",
    "stack",
    "brightness",
    "zoom",
    "copy",
    "cut",
    "paste",
    "select all",
    "mute",
    "unmute",
    "microphone mute",
    "microphone on",
    "speaker",
    "update",
    "previous version",
    "what time is it",
    "date",
    "battery",
    "full screen",
    "fullscreen",
    "full width",
    "move left",
    "move right",
    "workspace",
    "send to workspace",
    "send and stay",
];

#[test]
fn phrase_table_covers_every_phrase_tehuti_owns() {
    let listing = command_listing();
    let phrases: Vec<_> = listing
        .lines()
        .skip(1)
        .filter_map(|line| line.split('\t').nth(1))
        .flat_map(|words| words.split(", "))
        .collect();
    for phrase in OWNED_PHRASES {
        assert!(phrases.contains(phrase), "missing {phrase}");
    }
    assert!(!listing.contains("Öffne"), "test verb in the production listing");
}

#[test]
fn phrase_table_marks_apne_as_a_norwegian_launcher_word() {
    use tehuti_core::unit_verbs::{DestinationKind, LauncherRequest, launcher_request};
    assert!(command_listing().contains("open\topen, åpne (Norwegian)\tfixed words then tail\tyes"));
    assert_eq!(
        launcher_request("ÅPNE kalender"),
        Some(LauncherRequest {
            kind: DestinationKind::Application,
            query: "kalender".into()
        })
    );
}

#[test]
fn unicode_template_prefixes_leave_the_spoken_tail_intact() {
    let mut context = parse_context(
        "app_id = '*'\n[speech]\n'Öffne <name>' = { text = 'Name {name}' }\n'Zähle <number>' = { text = 'Count {number}' }\n'Wähle <project>' = { text = 'cd {project}' }"
    ).unwrap();
    context.set_projects(vec![("Orchid".into(), "/Home/Orchid".into())]);
    for (heard, expected) in [
        ("O\u{308}FFNE Étoile-Bleue!", "Name Étoile-Bleue"),
        ("ZÄHLE twenty", "Count 20"),
        ("WÄHLE orchid", "cd '/Home/Orchid'"),
    ] {
        assert_eq!(
            context.speech_action(heard),
            Some(Action::Text {
                text: Text::new(expected.into()).unwrap()
            })
        );
    }
    assert_eq!(context.speech_action("Öffnen Étoile"), None);
}

#[test]
fn literal_prefixes_keep_their_separators_and_the_original_tail() {
    use tehuti_core::phrases::saved_destination_name;
    assert_eq!(saved_destination_name("Save this as Åse's #1."), Some("Åse's #1"));
    for heard in [
        "Save this as?",
        "Save this as: Library",
        "Save  this as Library",
        "Save this as\tLibrary",
    ] {
        assert_eq!(saved_destination_name(heard), None, "{heard}");
    }
    let context =
        parse_context("app_id = '*'\n[speech]\n'Öffne: <name>' = { text = 'Name {name}' }").unwrap();
    assert_eq!(
        context.speech_action("ÖFFNE: Änne!"),
        Some(Action::Text {
            text: Text::new("Name Änne".into()).unwrap()
        })
    );
    assert_eq!(context.speech_action("ÖFFNE! Änne"), None);
    assert_eq!(context.speech_action("ÖFFNE Änne"), None);
}

#[test]
fn an_incomplete_project_command_does_not_fall_back_to_a_shorter_verb() {
    for heard in ["work on", "work on on"] {
        assert_eq!(tehuti_core::unit_verbs::launcher_request(heard), None);
        assert!(tehuti_core::phrase_reaches_contexts(heard));
    }
}

#[test]
fn settings_reservations_match_only_the_fixed_phrases() {
    for phrase in ["pop the hood", "Up the hood.", "Open settings?", "SETTINGS!"] {
        assert!(!tehuti_core::phrase_reaches_contexts(phrase), "{phrase}");
        let reason = tehuti_core::phrases::reserved_reason(phrase).unwrap();
        assert!(reason.contains("settings phrase"), "{phrase}: {reason}");
    }
    for phrase in ["pop the food", "up-the-hood", "settings menu"] {
        assert!(tehuti_core::phrase_reaches_contexts(phrase), "{phrase}");
        assert_eq!(tehuti_core::phrases::reserved_reason(phrase), None, "{phrase}");
    }
}

#[test]
fn desktop_phrases_are_reserved_in_the_phrase_table() {
    let listing = command_listing();
    for line in [
        "show_desktop\tshow desktop, minimise everything, minimize everything\twhole phrase\tyes\tcommand overlay",
        "hide_desktop\thide desktop\twhole phrase\tyes\tcommand overlay",
        "toggle_desktop\ttoggle desktop\twhole phrase\tyes\tcommand overlay",
    ] {
        assert!(listing.lines().any(|row| row == line), "missing {line}");
    }
    for phrase in [
        "show desktop",
        "Minimise everything.",
        "Minimize everything!",
        "hide desktop",
        "Toggle desktop?",
    ] {
        assert!(!tehuti_core::phrase_reaches_contexts(phrase), "{phrase}");
        let reason = tehuti_core::phrases::reserved_reason(phrase).unwrap();
        assert!(reason.contains("desktop phrase"), "{phrase}: {reason}");
    }
}

#[test]
fn zoom_phrase_is_reserved_in_the_phrase_table() {
    let listing = command_listing();
    assert!(
        listing
            .lines()
            .any(|row| row == "zoom\tzoom\twhole phrase\tyes\tnowhere"),
        "missing reserved zoom row in listing"
    );
    for phrase in ["zoom", "Zoom.", "ZOOM!"] {
        assert!(!tehuti_core::phrase_reaches_contexts(phrase), "{phrase}");
        let reason = tehuti_core::phrases::reserved_reason(phrase).unwrap();
        assert!(reason.contains("zoom phrase"), "{phrase}: {reason}");
        assert!(
            !tehuti_core::speech_falls_through(&tehuti_core::State::default(), phrase),
            "{phrase}"
        );
    }
    for phrase in ["zoom in", "zoom out", "zoom pane"] {
        assert!(tehuti_core::phrase_reaches_contexts(phrase), "{phrase}");
        assert_eq!(tehuti_core::phrases::reserved_reason(phrase), None, "{phrase}");
    }
}

#[test]
fn clipboard_phrases_are_reserved_in_the_phrase_table() {
    let listing = command_listing();
    for line in [
        "copy\tcopy\twhole phrase\tyes\tcommand overlay",
        "cut\tcut\twhole phrase\tyes\tcommand overlay",
        "paste\tpaste\twhole phrase\tyes\tcommand overlay",
        "select_all\tselect all\twhole phrase\tyes\tcommand overlay",
    ] {
        assert!(listing.lines().any(|row| row == line), "missing {line}");
    }
    for phrase in ["copy", "Copy.", "CUT!", "paste?", "Select all."] {
        assert!(!tehuti_core::phrase_reaches_contexts(phrase), "{phrase}");
        let reason = tehuti_core::phrases::reserved_reason(phrase).unwrap();
        assert!(reason.contains("clipboard phrase"), "{phrase}: {reason}");
        assert!(
            !tehuti_core::speech_falls_through(&tehuti_core::State::default(), phrase),
            "{phrase}"
        );
    }
    for phrase in ["copy the file", "copy mode", "paste buffer", "select all items"] {
        assert!(tehuti_core::phrase_reaches_contexts(phrase), "{phrase}");
        assert_eq!(tehuti_core::phrases::reserved_reason(phrase), None, "{phrase}");
    }
}

#[test]
fn reserved_commands_do_not_fall_through() {
    for phrase in [
        "screenshot",
        "start recording",
        "brightness 27",
        "zoom",
        "scratch that",
        "invoke help",
    ] {
        assert!(
            !tehuti_core::speech_falls_through(&tehuti_core::State::default(), phrase),
            "{phrase}"
        );
    }
}

#[test]
fn every_tool_word_counts_as_handled_speech() {
    use tehuti_core::{dispatch::State as DispatchState, step, tool_words::TOOL_WORDS};
    use tehuti_protocol::Event;

    let without_focus = DispatchState::default();
    let editor =
        parse_context("app_id = 'editor'\n[buttons]\n[speech]\n'save it' = { notify = 'saved' }\n").unwrap();
    let (focused_core, _) = step(
        tehuti_core::State::with_contexts(vec![editor]),
        &Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        },
    );
    let with_focus = DispatchState::new(focused_core);
    let typing = parse_context("app_id = 'notes'\nunmatched_speech = 'type'\n[buttons]\n[speech]\n").unwrap();
    let (typing_core, _) = step(
        tehuti_core::State::with_contexts(vec![typing]),
        &Event::Focus {
            app_id: Some("notes".into()),
            title: String::new(),
        },
    );
    let with_unmatched_type = DispatchState::new(typing_core);

    for (label, state) in [
        ("without focus", &without_focus),
        ("with focus", &with_focus),
        ("with unmatched_speech = type", &with_unmatched_type),
    ] {
        for (word, _) in TOOL_WORDS {
            assert!(!state.speech_falls_through(word), "{word} fell through ({label})");
        }
        assert!(
            state.speech_falls_through("zebra quartz umbrella"),
            "unknown phrase should fall through ({label})"
        );
    }
}

#[test]
fn tool_words_have_no_unmatched_speech_commands() {
    use tehuti_core::{dispatch::State as DispatchState, step, tool_words::TOOL_WORDS};
    use tehuti_protocol::Event;

    let editor = parse_context(
        "app_id = 'editor'\n[buttons]\n[speech]\n'mute' = { notify = 'muted' }\n'pause' = { notify = 'paused' }\n",
    )
    .unwrap();
    let (focused_core, _) = step(
        tehuti_core::State::with_contexts(vec![editor]),
        &Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        },
    );
    let state = DispatchState::new(focused_core);
    for (word, _) in TOOL_WORDS {
        assert_eq!(state.unmatched_speech_commands(word), None, "{word}");
        let decorated = format!("{}.", word.to_uppercase());
        assert_eq!(state.unmatched_speech_commands(&decorated), None, "{decorated}");
    }
    assert_eq!(
        state.unmatched_speech_commands("zebra quartz umbrella"),
        Some(vec!["mute".into(), "pause".into()])
    );
}

#[test]
fn every_built_in_phrase_counts_as_handled_speech() {
    use tehuti_core::{
        Level,
        dispatch::{self, Input, State as DispatchState},
        step,
    };
    use tehuti_protocol::{Adjuster, Event};

    let editor =
        parse_context("app_id = 'editor'\n[buttons]\n[speech]\n'save it' = { notify = 'saved' }\n").unwrap();
    let (focused_core, _) = step(
        tehuti_core::State::with_contexts(vec![editor]),
        &Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        },
    );
    let adjuster: Adjuster =
        toml::from_str("name = 'contrast'\nminimum = 0\nmaximum = 200\nvalue = 80\n").unwrap();
    let (state, _) = dispatch::step(
        DispatchState::new(focused_core),
        Input::Adjusters(vec![(3, adjuster)]),
    );
    assert_eq!(state.core().level(), Level::App);

    for phrase in [
        "stack",
        "width",
        "height",
        "volume",
        "type hello",
        "type enter",
        "type, enter",
        "new notes",
        "tab left",
        "tab right",
        "save this as notes",
        "birds of a feather",
        "Birds of a feather.",
        "contrast",
        "Contrast.",
        "zoom",
    ] {
        assert!(!state.speech_falls_through(phrase), "{phrase} fell through");
        assert_eq!(state.unmatched_speech_commands(phrase), None, "{phrase}");
    }
    for phrase in [
        "zebra quartz umbrella",
        "type",
        "type   ",
        "save this as",
        "birds of a feather!",
    ] {
        assert!(state.speech_falls_through(phrase), "{phrase} should fall through");
    }
}

#[test]
fn tab_phrases_fall_through_in_column_level() {
    use tehuti_core::{Level, dispatch::State as DispatchState, step};
    use tehuti_protocol::{ButtonName, ButtonState, Event};

    let editor =
        parse_context("app_id = 'editor'\n[buttons]\n[speech]\n'save it' = { notify = 'saved' }\n").unwrap();
    let (core, _) = step(
        tehuti_core::State::with_contexts(vec![editor]),
        &Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        },
    );
    let (core, _) = step(
        core,
        &Event::Button {
            name: ButtonName::Guide,
            state: ButtonState::Pressed,
        },
    );
    let (core, _) = step(
        core,
        &Event::Button {
            name: ButtonName::Guide,
            state: ButtonState::Released,
        },
    );
    assert_eq!(core.level(), Level::Columns);
    let state = DispatchState::new(core);

    assert!(state.speech_falls_through("tab left"));
    assert!(state.speech_falls_through("tab right"));
    assert!(!state.speech_falls_through("stack"));
}

#[test]
fn duplicate_adjuster_names_fall_through() {
    use core::time::Duration;
    use tehuti_core::{
        dispatch::{self, Input, State as DispatchState},
        step,
    };
    use tehuti_protocol::{Adjuster, Event, Text};

    let editor =
        parse_context("app_id = 'editor'\n[buttons]\n[speech]\n'save it' = { notify = 'saved' }\n").unwrap();
    let (focused_core, _) = step(
        tehuti_core::State::with_contexts(vec![editor]),
        &Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        },
    );
    let contrast: Adjuster =
        toml::from_str("name = 'contrast'\nminimum = 0\nmaximum = 200\nvalue = 80\n").unwrap();
    let exposure: Adjuster =
        toml::from_str("name = 'exposure'\nminimum = 0\nmaximum = 100\nvalue = 50\n").unwrap();
    let (state, _) = dispatch::step(
        DispatchState::new(focused_core),
        Input::Adjusters(vec![(3, contrast.clone()), (4, contrast), (5, exposure)]),
    );

    assert!(state.speech_falls_through("contrast"));
    assert_eq!(
        state.unmatched_speech_commands("contrast"),
        Some(vec!["save it".into()])
    );
    assert!(!state.speech_falls_through("exposure"));
    assert_eq!(state.unmatched_speech_commands("exposure"), None);

    let (after_duplicate, _) = dispatch::step(
        state,
        Input::Event {
            event: Event::Speech {
                text: Text::new("contrast".into()).unwrap(),
            },
            elapsed: Duration::ZERO,
        },
    );
    assert!(after_duplicate.adjuster().is_none());
}
