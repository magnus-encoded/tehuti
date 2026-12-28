#![cfg(test)]

use core::{num::NonZeroU8, time::Duration};
use tehuti_core::{
    adjuster::SizeAxis,
    desktop::DesktopAction,
    dispatch::{Effect, Input, Page, State, UpdatesRow, step},
    menu::Command,
    quick_info::InfoItem,
    unit_verbs::{DestinationKind, LauncherRequest},
};
use tehuti_protocol::{Action, ButtonName, ButtonState, Event, KeyName, LayoutAction, Text, parse_context};

fn say(state: State, words: &str) -> (State, Vec<Effect>) {
    send_event(
        state,
        Event::Speech {
            text: Text::new(words.into()).unwrap(),
        },
    )
}

fn send_event(mut state: State, event: Event) -> (State, Vec<Effect>) {
    let mut input = Input::Event {
        elapsed: Duration::ZERO,
        event,
    };
    let mut trace = Vec::new();
    for _ in 0..32 {
        let effects;
        (state, effects) = step(state, input);
        input = Input::Resume;
        for effect in effects {
            if effect == Effect::Supervise {
                input = Input::Supervised(vec![]);
            } else if matches!(effect, Effect::PollSpeech(_)) {
                input = Input::SpeechPolled(vec![]);
            } else if matches!(effect, Effect::QueryPlugin(_)) {
                input = Input::PluginActive(false);
            } else if matches!(effect, Effect::DispatchPlugin { .. }) {
                input = Input::PluginRequest(None);
            } else if effect == Effect::ReadClock {
                input = Input::ClockRead(Duration::ZERO);
            }
            trace.push(effect);
        }
        if state.busy() == 0 {
            return (state, trace);
        }
    }
    panic!("unfinished dispatch: {trace:?}");
}

fn press_for(state: State, name: ButtonName, elapsed: Duration) -> State {
    let button = |edge| Event::Button { name, state: edge };
    let (state, _) = send_event(state, button(ButtonState::Pressed));
    let (state, _) = send_event(state, Event::Tick { elapsed });
    send_event(state, button(ButtonState::Released)).0
}

fn assert_opens_settings(state: State, phrase: &str) {
    let passthrough = state.core().passthrough();
    let (state, effects) = say(state, phrase);
    assert!(state.settings().open, "{phrase}: {effects:?}");
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Apply(_) | Effect::OpenLauncher(_))),
        "{phrase}: {effects:?}"
    );
    if passthrough {
        assert!(state.overlay_owns_pad(), "{phrase}");
        let state = press_for(state, ButtonName::East, Duration::ZERO);
        assert!(!state.settings().open, "{phrase}");
        assert!(!state.overlay_owns_pad(), "{phrase}");
        assert!(state.core().passthrough(), "{phrase}");
    }
}

#[test]
fn settings_opens_on_each_accepted_phrase() {
    for phrase in ["pop the hood", "up the hood", "open settings", "settings"] {
        assert_opens_settings(State::default(), phrase);
    }
    let (state, effects) = say(State::default(), "Open Settings Manager.");
    assert!(!state.settings().open);
    assert!(effects.contains(&Effect::OpenLauncher(LauncherRequest {
        kind: DestinationKind::Application,
        query: "settings manager".into(),
    })));
}

#[test]
fn settings_phrases_take_priority_over_contexts_even_during_pad_passthrough() {
    for passthrough in [false, true] {
        let context = parse_context(&format!(
            "app_id = 'game'\n[pad]\npassthrough = {passthrough}\n[speech]\n\
             'settings' = {{ key = 'enter' }}\n'open settings' = {{ key = 'tab' }}"
        ))
        .unwrap();
        let (initial, _) = send_event(
            State::new(tehuti_core::State::with_contexts(vec![context])),
            Event::Focus {
                app_id: Some("game".into()),
                title: String::new(),
            },
        );
        assert_eq!(initial.core().passthrough(), passthrough);
        for phrase in ["Pop the hood.", "Up the hood!", "Settings!", "Open settings?"] {
            assert_opens_settings(initial.clone(), phrase);
        }
        if passthrough {
            let columns = press_for(initial.clone(), ButtonName::Guide, Duration::ZERO);
            assert_eq!(columns.core().level(), tehuti_core::Level::Columns);
            assert_opens_settings(columns, "settings");
            let taken_back = press_for(initial, ButtonName::Select, Duration::from_millis(500));
            assert!(!taken_back.core().passthrough());
            assert_opens_settings(taken_back, "open settings");
        }
    }
}

#[test]
fn settings_phrases_ignore_case_and_trailing_punctuation() {
    for phrase in ["Up the hood.", "SETTINGS!", "Open settings?", "POP THE HOOD?!"] {
        assert_opens_settings(State::default(), phrase);
    }
}

#[test]
fn settings_stays_closed_for_pop_the_food() {
    let (state, _) = say(State::default(), "pop the food");
    assert!(!state.settings().open);
    assert_opens_settings(state, "up the hood");
}

fn action_cases() -> Vec<(&'static str, Action)> {
    let key = |key| Action::Key { key, mods: vec![] };
    let typed = |words: &str| Action::Text {
        text: Text::new(words.into()).unwrap(),
    };
    let layout = |action| Action::Layout { action };
    let two = NonZeroU8::new(2).unwrap();
    vec![
        ("close", Action::Close),
        ("tab left", key(KeyName::Tab)),
        ("tab right", key(KeyName::Enter)),
        ("scratch that", key(KeyName::Backspace)),
        ("type Enter", key(KeyName::Enter)),
        ("type Orchid!", typed("Orchid! ")),
        ("invoke Code Review", typed("/code-review ")),
        ("full screen", layout(LayoutAction::ToggleFullscreen)),
        ("fullscreen", layout(LayoutAction::ToggleFullscreen)),
        ("full width", layout(LayoutAction::MaximizeColumn)),
        ("move left", layout(LayoutAction::MoveColumnLeft)),
        ("move right", layout(LayoutAction::MoveColumnRight)),
        ("workspace two", layout(LayoutAction::FocusWorkspace(two))),
        (
            "send to workspace 2",
            layout(LayoutAction::MoveColumnToWorkspace(two)),
        ),
        (
            "send to workspace 2 and stay",
            layout(LayoutAction::MoveColumnToWorkspaceStay(two)),
        ),
        (
            "send and stay two",
            layout(LayoutAction::MoveColumnToWorkspaceStay(two)),
        ),
        (
            "send and stay workspace 2",
            layout(LayoutAction::MoveColumnToWorkspaceStay(two)),
        ),
        (
            "send and stay to 2",
            layout(LayoutAction::MoveColumnToWorkspaceStay(two)),
        ),
        (
            "send and stay to workspace 2",
            layout(LayoutAction::MoveColumnToWorkspaceStay(two)),
        ),
    ]
}

fn effect_cases() -> Vec<(&'static str, Effect)> {
    let launch = |kind, query: &str| {
        Effect::OpenLauncher(LauncherRequest {
            kind,
            query: query.into(),
        })
    };
    let configure = || Effect::ConfigureCurrentContext { app_id: None };
    vec![
        ("open Notes", launch(DestinationKind::Application, "notes")),
        ("åpne Notater", launch(DestinationKind::Application, "notater")),
        ("work on Notes", launch(DestinationKind::Project, "notes")),
        ("work Notes", launch(DestinationKind::Project, "notes")),
        ("new", launch(DestinationKind::Creation, "")),
        ("new Notes", launch(DestinationKind::Creation, "notes")),
        ("configure", configure()),
        ("configure context", configure()),
        ("configure this app", configure()),
        ("configure microphone", Effect::ListMicrophones),
        ("konfigurer", configure()),
        ("konfigurer denne appen", configure()),
        ("konfigurer kontekst", configure()),
        ("konfigurer mikrofon", Effect::ListMicrophones),
        ("screenshot", Effect::RunMenuCommand(Command::Screenshot)),
        (
            "screenshot window",
            Effect::RunMenuCommand(Command::ScreenshotWindow),
        ),
        ("start recording", Effect::RunMenuCommand(Command::StartRecording)),
        ("stop recording", Effect::RunMenuCommand(Command::StopRecording)),
        ("mouse mode", Effect::MouseMode(true)),
        ("width", Effect::ReadWindowSize(SizeAxis::Width)),
        ("height", Effect::ReadWindowSize(SizeAxis::Height)),
        ("volume", Effect::ReadVolume),
        ("brightness", Effect::ReadBrightness),
        ("brightness maximum", Effect::SetBrightness(100)),
        ("brightness minimum", Effect::SetBrightness(1)),
        ("brightness 40 percent", Effect::SetBrightness(40)),
        ("mute", Effect::SetMute(true)),
        ("unmute", Effect::SetMute(false)),
        ("microphone mute", Effect::SetMicrophoneMute(true)),
        ("microphone on", Effect::SetMicrophoneMute(false)),
        ("speaker", Effect::ListAudioOutputs),
        (
            "speaker Headphones",
            Effect::SelectAudioOutput("headphones".into()),
        ),
        ("what time is it", Effect::ShowInfo(InfoItem::Time)),
        ("date", Effect::ShowInfo(InfoItem::Date)),
        ("battery", Effect::ShowInfo(InfoItem::Battery)),
        ("show desktop", Effect::Desktop(DesktopAction::Show)),
        ("minimise everything", Effect::Desktop(DesktopAction::Show)),
        ("minimize everything", Effect::Desktop(DesktopAction::Show)),
        ("hide desktop", Effect::Desktop(DesktopAction::Hide)),
        ("toggle desktop", Effect::Desktop(DesktopAction::Toggle)),
        ("birds of a feather", Effect::UnlockWallpapers),
    ]
}

#[test]
fn every_phrase_the_route_matched_before_still_reaches_the_same_action() {
    let context = parse_context(
        "app_id = '*'\n[buttons]\nleft_bumper = { key = 'tab' }\nright_bumper = { key = 'enter' }",
    )
    .unwrap();
    let initial = State::new(tehuti_core::State::with_contexts(vec![context]));
    for (phrase, action) in action_cases() {
        let (_, effects) = say(initial.clone(), phrase);
        let applied: Vec<_> = effects
            .iter()
            .filter(|effect| matches!(effect, Effect::Apply(_)))
            .collect();
        assert_eq!(applied, [&Effect::Apply(action)], "{phrase}: {effects:?}");
    }
    for (phrase, effect) in effect_cases() {
        let (_, effects) = say(State::default(), phrase);
        assert!(effects.contains(&effect), "{phrase}: {effects:?}");
    }
    assert!(say(State::default(), "keyboard").0.keyboard().is_open());
    assert!(say(State::default(), "pop the hood").0.settings().open);
    assert!(
        say(State::default(), "what can I say?")
            .0
            .command_overlay()
            .is_some()
    );
    assert!(say(State::default(), "stack").0.adjuster().unwrap().is_stack());
    for (phrase, row) in [
        ("update", UpdatesRow::Install),
        ("previous version", UpdatesRow::PreviousVersion),
    ] {
        let (state, _) = say(State::default(), phrase);
        assert_eq!(state.settings().page, Page::Updates);
        assert_eq!(state.settings().updates.row, row);
    }
    let (state, _) = step(State::default(), Input::Controllers(vec!["Game Pad".into()]));
    let (mut state, _) = say(state, "configure microphone");
    for (phrase, enabled) in [("game pad off", false), ("game pad on", true)] {
        let effects;
        (state, effects) = say(state, phrase);
        assert!(
            effects.contains(&Effect::SettingsControllerEnabled {
                name: "Game Pad".into(),
                enabled
            }),
            "{phrase}: {effects:?}"
        );
    }
    check_save_destination();
}

fn check_save_destination() {
    use smithay::reexports::wayland_server::Display;
    use tehuti::state::Compositor;
    let display = Display::<Compositor>::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    let phrase = "SAVE THIS AS Café Nord!";
    assert_eq!(
        tehuti_core::phrases::saved_destination_name(phrase),
        Some("Café Nord")
    );
    compositor.say(Text::new(phrase.into()).unwrap());
    assert_eq!(
        compositor.visible_notice_text().as_deref(),
        Some("NO FOCUSED WINDOW")
    );
}

#[test]
fn only_whole_media_phrases_interrupt_dictation() {
    let context = parse_context("app_id = 'editor'\nunmatched_speech = 'type'\n[buttons]").unwrap();
    let (initial, _) = send_event(
        State::new(tehuti_core::State::with_contexts(vec![context])),
        Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        },
    );
    for phrase in ["play", "pause", "Play the music.", "Pause the music!"] {
        assert!(!initial.speech_falls_through(phrase), "{phrase}");
        let (_, effects) = say(initial.clone(), phrase);
        assert!(
            !effects.iter().any(|effect| matches!(effect, Effect::Apply(_))),
            "{phrase}: {effects:?}"
        );
    }
    for phrase in [
        "play the music tomorrow",
        "I need a pause.",
        "pause for a moment",
        "press play",
        "play music",
        "replay",
        "pause-the-music",
    ] {
        let (_, effects) = say(initial.clone(), phrase);
        assert!(
            effects.contains(&Effect::Apply(Action::Text {
                text: Text::new(format!("{phrase} ")).unwrap(),
            })),
            "{phrase}: {effects:?}"
        );
    }
}

#[test]
fn focused_and_global_media_mappings_send_their_own_keys() {
    let contexts = vec![
        parse_context("app_id = '*'\n[speech]\nplay = { key = 'enter' }\npause = { key = 'tab' }").unwrap(),
        parse_context("app_id = 'editor'\n[speech]\npause = { key = 'space' }").unwrap(),
    ];
    let (initial, _) = send_event(
        State::new(tehuti_core::State::with_contexts(contexts)),
        Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        },
    );
    for (phrase, key) in [("Pause.", KeyName::Space), ("play", KeyName::Enter)] {
        let (_, effects) = say(initial.clone(), phrase);
        assert!(
            effects.contains(&Effect::Apply(Action::Key {
                key,
                mods: Vec::new()
            })),
            "{phrase}: {effects:?}"
        );
        assert!(
            !effects.iter().any(|effect| matches!(effect, Effect::Playback(_))),
            "{phrase}: {effects:?}"
        );
    }
}

fn editor_with_app(name: &str, mappings: &str) -> State {
    editor_with_apps(vec![("example".into(), name.into())], mappings)
}

fn editor_with_apps(names: Vec<(String, String)>, mappings: &str) -> State {
    let editor = parse_context(&format!(
        "app_id = 'editor'\nunmatched_speech = 'type'\n[speech]\n{mappings}"
    ))
    .unwrap();
    let mut core = tehuti_core::State::with_contexts(vec![editor]);
    core.set_app_names(names);
    let (state, _) = send_event(
        State::new(core),
        Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        },
    );
    step(
        state,
        Input::TextField {
            active: true,
            changed: true,
            kind: tehuti_core::keyboard::FieldKind::Normal,
        },
    )
    .0
}

fn installed_apps() -> tehuti::destinations::Table {
    let root = tempfile::tempdir().unwrap();
    let apps = root.path().join("applications");
    std::fs::create_dir(&apps).unwrap();
    std::fs::write(
        apps.join("example.desktop"),
        "[Desktop Entry]\nType=Application\nName=Codex\n",
    )
    .unwrap();
    tehuti::destinations::Table::read(
        root.path(),
        &root.path().join("projects"),
        &[root.path().into()],
        &[],
        &[],
    )
    .unwrap()
}

fn assert_no_typing_or_launch(effects: &[Effect]) {
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Apply(_) | Effect::ChooseLauncher(_))),
        "{effects:?}"
    );
}

fn ask_to_open(phrase: &str) -> State {
    let table = installed_apps();
    let state = editor_with_apps(table.app_names(), "");
    assert!(!state.speech_falls_through(phrase), "{phrase}");
    let (state, effects) = say(state, phrase);
    assert_no_typing_or_launch(&effects);
    let request = effects
        .iter()
        .find_map(|effect| {
            let Effect::OpenLauncher(request) = effect else {
                return None;
            };
            Some(request)
        })
        .unwrap_or_else(|| panic!("{phrase}: {effects:?}"));
    assert_eq!(request.kind, DestinationKind::Application);
    assert_eq!(request.query, "codex");
    let (rows, _) = tehuti::launcher::destinations(table.entries(), request.kind, Some("editor"));
    let launcher = tehuti_core::launcher::Launcher::new(&request.query, rows, None);
    let (state, opening) = step(state, Input::Launcher(Box::new(launcher)));
    assert_no_typing_or_launch(&opening);
    let (state, timer) = send_event(
        state,
        Event::Tick {
            elapsed: Duration::from_secs(10),
        },
    );
    assert_no_typing_or_launch(&timer);
    let list = state.choice_list().expect("waiting for confirmation");
    let first = list.candidates().first().unwrap();
    assert_eq!(first.candidate.name, "Codex");
    assert_eq!(list.selected(), Some(first.choice));
    state
}

fn assert_dictated(state: State, phrase: &str) {
    let (_, effects) = say(state, phrase);
    assert!(
        effects.contains(&Effect::Apply(Action::Text {
            text: Text::new(format!("{phrase} ")).unwrap(),
        })),
        "{phrase}: {effects:?}"
    );
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::OpenLauncher(_))),
        "{phrase}: {effects:?}"
    );
}

#[test]
fn a_joined_open_and_app_name_opens_the_launcher() {
    for phrase in ["OpenCodex", "Open Codex."] {
        let _state = ask_to_open(phrase);
    }
    assert_dictated(editor_with_app("Codex", ""), "OpenCodex tomorrow");
}

#[test]
fn a_word_that_sounds_like_open_before_an_app_name_opens_the_launcher() {
    for phrase in ["Upon Codex", "Oppen Codex!"] {
        let _state = ask_to_open(phrase);
    }
    for phrase in ["Upon arrival", "Upon Codex tomorrow", "Upon Code"] {
        assert_dictated(editor_with_app("Codex", ""), phrase);
    }
}

#[test]
fn a_bare_app_name_asks_in_the_launcher() {
    let mut state = ask_to_open("Codex");
    for edge in [ButtonState::Pressed, ButtonState::Released] {
        let effects;
        (state, effects) = send_event(
            state,
            Event::Button {
                name: ButtonName::East,
                state: edge,
            },
        );
        assert_no_typing_or_launch(&effects);
    }
    assert!(state.choice_list().is_none());
}

#[test]
fn a_sentence_that_mentions_an_app_is_typed() {
    for phrase in ["We should open Codex tomorrow", "Codex wrote this part"] {
        assert_dictated(editor_with_app("Codex", ""), phrase);
    }
}

#[test]
fn a_context_phrase_wins_over_a_misheard_open() {
    for phrase in ["upon codex", "opencodex", "codex"] {
        let state = editor_with_app("Codex", &format!("'{phrase}' = {{ key = 'enter' }}"));
        let (_, effects) = say(state, phrase);
        assert!(
            effects.contains(&Effect::Apply(Action::Key {
                key: KeyName::Enter,
                mods: Vec::new()
            })),
            "{phrase}: {effects:?}"
        );
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::OpenLauncher(_))),
            "{phrase}: {effects:?}"
        );
    }
}

proptest::proptest! {
    #[test]
    fn six_or_more_words_are_dictated_even_when_the_app_name_matches(
        prefix in proptest::sample::select(vec!["Open ", "Open", "Upon ", ""]),
        words in proptest::collection::vec("[a-z]{1,8}", 4..20),
    ) {
        let name = format!("Codex {}", words.join(" "));
        let phrase = format!("{prefix}{name}");
        proptest::prop_assume!(phrase.split_whitespace().count() >= 6);
        assert_dictated(editor_with_app(&name, ""), &phrase);
    }
}
