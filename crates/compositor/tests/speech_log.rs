#![cfg(test)]

use core::time::Duration;
use smithay::{input::keyboard::Keycode, reexports::wayland_server::Display};
use std::{
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::Instant,
};
use tehuti::{
    display_mode_store::Store,
    modality_log::{FileSink, Stamp},
    speech::{
        resolver::{ApiKey, OptIn, Resolver, Transport},
        resolver_worker::{Link, Reply, Worker},
    },
    speech_log::{self, Backend, Correction, Line, Outcome, Record, SkipReason, TakeLog, report},
    state::{ClientState, Compositor},
};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_compositor::WlCompositor, wl_keyboard::WlKeyboard, wl_registry::WlRegistry, wl_seat::WlSeat,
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

const DAY_MS: u64 = 86_400_000;
const ESCAPE: u32 = 1;

struct Session {
    root: tempfile::TempDir,
    display: Display<Compositor>,
    compositor: Compositor,
    spoken: u64,
}

impl Session {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let switch = root.path().join("modality-log");
        std::fs::write(&switch, "on\n").unwrap();
        compositor.load_speech_log(&Store::new(switch), root.path().join("speech.jsonl"), 7);
        Self {
            root,
            display,
            compositor,
            spoken: 0,
        }
    }

    fn path(&self) -> PathBuf {
        self.root.path().join("speech.jsonl")
    }

    fn contexts(&mut self, sources: &[&str]) {
        let contexts = sources
            .iter()
            .map(|source| tehuti_protocol::parse_context(source).unwrap())
            .collect();
        self.compositor.reload_contexts(Ok(contexts));
    }

    fn focus(&mut self, app_id: &str) {
        self.compositor.handle(&Event::Focus {
            app_id: Some(app_id.into()),
            title: String::new(),
        });
    }

    fn say(&mut self, text: &str) {
        say(&mut self.compositor, &mut self.spoken, text);
    }

    fn press(&mut self, name: ButtonName) {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            self.compositor.handle(&Event::Button { name, state });
        }
    }

    fn escape(&mut self) {
        for pressed in [true, false] {
            self.compositor
                .host_key(Keycode::new(ESCAPE.saturating_add(8)), pressed);
        }
    }

    fn wait_past_the_window(&mut self) {
        let span = TakeLog::<Vec<String>>::WINDOW.saturating_add(Duration::from_secs(1));
        self.compositor.start_time = self.compositor.start_time.checked_sub(span).unwrap();
    }

    fn records(&self) -> Vec<Record> {
        records(&lines(&self.path()))
    }

    fn takes(&self) -> Vec<(u64, speech_log::Context, Outcome)> {
        takes(&self.records())
    }

    fn corrections(&self) -> Vec<(u64, Correction)> {
        corrections(&self.records())
    }
}

fn say(compositor: &mut Compositor, sessions: &mut u64, text: &str) {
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
        session: *sessions,
        text: Text::new(text.into()).unwrap(),
    });
    *sessions = sessions.saturating_add(1);
}

fn lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn records(lines: &[String]) -> Vec<Record> {
    lines
        .iter()
        .map(|line| serde_json::from_str::<Line>(line).map(|parsed| parsed.record))
        .collect::<Result<_, _>>()
        .unwrap()
}

fn takes(records: &[Record]) -> Vec<(u64, speech_log::Context, Outcome)> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Take {
                take,
                context,
                outcome,
                ..
            } => Some((*take, context.clone(), outcome.clone())),
            Record::Correction { .. } => None,
        })
        .collect()
}

fn corrections(records: &[Record]) -> Vec<(u64, Correction)> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Correction { take, correction } => Some((*take, correction.clone())),
            Record::Take { .. } => None,
        })
        .collect()
}

const EDITOR: &str = "app_id = 'editor'\nlabel = 'Writing'\n[buttons]\nnorth = { key = 's', mods = ['ctrl'] }\n[speech]\nhotwords = ['quill', 'margin']\n'Save it' = { key = 's', mods = ['ctrl'] }\n'Bold it' = { key = 'b', mods = ['ctrl'] }\n";

#[test]
fn only_explicit_on_enables_logging() {
    let root = tempfile::tempdir().unwrap();
    let switch_path = root.path().join("modality-log");
    let switch = Store::new(switch_path.clone());
    assert!(
        !speech_log::enabled(&switch),
        "an absent switch keeps speech takes off"
    );
    for value in ["off", "", "yes", "true", "ON "] {
        std::fs::write(&switch_path, format!("{value}\n")).unwrap();
        assert!(!speech_log::enabled(&switch), "switch {value:?}");
    }
    std::fs::write(&switch_path, "on\n").unwrap();
    assert!(speech_log::enabled(&switch));

    let display = Display::<Compositor>::new().unwrap();
    let log_path = root.path().join("speech.jsonl");
    std::fs::remove_file(&switch_path).unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    let mut sessions = 0;
    compositor.load_speech_log(&Store::new(switch_path.clone()), log_path.clone(), 7);
    say(&mut compositor, &mut sessions, "zebra quartz umbrella");
    assert!(
        !log_path.exists(),
        "nothing is written while the switch is absent"
    );
    std::fs::write(&switch_path, "off\n").unwrap();
    compositor.load_speech_log(&Store::new(switch_path.clone()), log_path.clone(), 7);
    say(&mut compositor, &mut sessions, "zebra quartz umbrella");
    assert!(!log_path.exists(), "nothing is written while the switch is off");
    std::fs::write(&switch_path, "on\n").unwrap();
    compositor.load_speech_log(&Store::new(switch_path), log_path.clone(), 7);
    say(&mut compositor, &mut sessions, "zebra quartz umbrella");
    let text = std::fs::read_to_string(&log_path).unwrap();
    assert!(text.contains("zebra quartz umbrella"), "{text}");
}

#[test]
fn the_speech_log_is_private_to_its_owner() {
    use std::os::unix::fs::PermissionsExt as _;
    let mut session = Session::new();
    session.focus("editor");
    session.say("zebra quartz umbrella");
    let mode = std::fs::metadata(session.path()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "speech.jsonl mode {mode:o}");

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("speech.jsonl");
    std::fs::write(&path, "").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    drop(FileSink::open_private(path.clone(), FileSink::DEFAULT_CAP_BYTES).unwrap());
    let reused = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(reused & 0o777, 0o600, "a file left from before is restricted too");
}

#[test]
fn takes_record_the_live_context() {
    const SIDECAR: &str = r"import sys,json
print(json.dumps({'ready':True,'device':'cpu','compute_type':'int8'}),flush=True)
for line in sys.stdin:
 pass
";
    let mut session = Session::new();
    session
        .compositor
        .set_speech(tehuti::speech::SpeechProcess::new(vec![
            "python3".into(),
            "-u".into(),
            "-c".into(),
            SIDECAR.into(),
        ]));
    let deadline = Instant::now().checked_add(Duration::from_secs(10)).unwrap();
    while !session.compositor.speech_ready() {
        assert!(Instant::now() < deadline, "the sidecar never became ready");
        session.compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(5),
        });
        thread::sleep(Duration::from_millis(5));
    }
    session.contexts(&[
        EDITOR,
        "app_id = '*'\n[buttons]\n[speech]\nhotwords = ['tehuti']\n",
    ]);
    session.focus("editor");
    session.compositor.handle(&Event::Button {
        name: ButtonName::LeftTrigger,
        state: ButtonState::Pressed,
    });
    session.say("zebra quartz umbrella");
    let (_, context, _) = session.takes().pop().unwrap();
    assert_eq!(context.app_id.as_deref(), Some("editor"));
    assert_eq!(context.context.as_deref(), Some("Writing"));
    assert_eq!(context.pad_layer.as_deref(), Some("application"));
    assert_eq!(context.held_buttons, vec!["left_trigger".to_owned()]);
    assert_eq!(context.hints_offered, 3, "two own hotwords and one global");
    assert_eq!(context.verbs_offered, 0, "no plugin offers verbs");
    assert_eq!(context.backend, Some(Backend::Cpu));

    session.compositor.handle(&Event::Button {
        name: ButtonName::LeftTrigger,
        state: ButtonState::Released,
    });
    session.say("keyboard");
    session.say("zebra quartz umbrella");
    let (_, typed, outcome) = session.takes().pop().unwrap();
    assert_eq!(typed.pad_layer.as_deref(), Some("keyboard"));
    assert!(typed.held_buttons.is_empty(), "{typed:?}");
    assert_eq!(outcome, Outcome::Typed);
}

#[test]
fn sidecar_transcripts_log_the_take_through_pad_capture_and_polling() {
    const SIDECAR: &str = r"import sys,json
print(json.dumps({'ready':True,'device':'cpu','compute_type':'int8'}),flush=True)
for line in sys.stdin:
 message=json.loads(line)
 if 'stop' in message and message.get('transcribe'):
  print(json.dumps({'session':message['stop'],'text':'save it'}),flush=True)
";
    let mut session = Session::new();
    session.contexts(&[EDITOR]);
    session.focus("editor");
    session
        .compositor
        .set_speech(tehuti::speech::SpeechProcess::new(vec![
            "python3".into(),
            "-u".into(),
            "-c".into(),
            SIDECAR.into(),
        ]));
    let deadline = Instant::now().checked_add(Duration::from_secs(10)).unwrap();
    while !session.compositor.speech_ready() {
        assert!(Instant::now() < deadline, "sidecar not ready");
        session.compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(5),
        });
        thread::sleep(Duration::from_millis(5));
    }
    for state in [ButtonState::Pressed, ButtonState::Released] {
        session.compositor.handle(&Event::Button {
            name: ButtonName::Record,
            state,
        });
        session.compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(300),
        });
    }
    while session.takes().is_empty() && Instant::now() < deadline {
        session.compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(5),
        });
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session.takes().len(), 1, "{:?}", session.records());
    assert_eq!(
        session.takes().first().unwrap().2,
        Outcome::Verb {
            verb: "save it".into()
        }
    );
}

#[test]
fn corrections_are_scoped_to_the_target_and_ten_seconds() {
    let mut session = Session::new();
    session.focus("editor");
    session.say("zebra one");
    session.focus("browser");
    session.say("zebra two");
    session.focus("terminal");
    session.escape();
    assert!(session.corrections().is_empty(), "the terminal has no take");
    session.focus("editor");
    session.press(ButtonName::East);
    session.wait_past_the_window();
    session.focus("browser");
    session.escape();
    session.say("zebra three");
    session.focus("terminal");
    session.say("zebra three");
    session.focus("browser");
    session.say("Zebra three.");
    let takes = session.takes();
    let number = |index: usize| takes.get(index).unwrap().0;
    assert_eq!(
        session.corrections(),
        vec![
            (number(0), Correction::Cancelled),
            (number(2), Correction::Repeated),
        ],
        "the browser's first take aged out and the terminal's repeat is another target"
    );
}

#[test]
fn one_spoken_undo_marks_only_the_latest_pending_take() {
    let mut session = Session::new();
    session.focus("editor");
    session.say("zebra one");
    session.say("zebra two");
    session.say("scratch that");
    let takes = session.takes();
    assert_eq!(takes.len(), 3);
    let second = takes.get(1).unwrap().0;
    assert_eq!(session.corrections(), vec![(second, Correction::Undone)]);
    session.say("scratch that");
    let first = takes.first().unwrap().0;
    assert_eq!(
        session.corrections(),
        vec![(second, Correction::Undone), (first, Correction::Undone)],
        "each undo marks one take, the latest still pending"
    );
}

#[test]
fn osk_character_and_picked_word_edits_correct_dictated_takes() {
    let mut session = Session::new();
    session.focus("chat");
    session.say("keyboard");
    assert!(session.compositor.on_screen_keyboard().is_open());
    session.say("see you tomorow");
    session.press(ButtonName::South);
    session.compositor.sample_sticks(tehuti_core::dispatch::Sticks {
        left: (0, 0),
        right: (0, 0),
    });
    session.compositor.sample_sticks(tehuti_core::dispatch::Sticks {
        left: (-1000, 0),
        right: (0, 0),
    });
    session.press(ButtonName::West);
    let (characters, words) = session.compositor.on_screen_keyboard().edit_counts();
    assert!(characters > 0 && words > 0, "edits {characters} {words}");
    session.press(ButtonName::East);
    assert!(!session.compositor.on_screen_keyboard().is_open());
    let takes = session.takes();
    let dictated = takes
        .iter()
        .find(|(_, _, outcome)| *outcome == Outcome::Typed)
        .unwrap()
        .0;
    assert_eq!(
        session.corrections(),
        vec![
            (dictated, Correction::OskWordEdit { edits: words }),
            (dictated, Correction::OskCharacterEdit { edits: characters }),
        ],
        "closing the keyboard is not a cancel, and the verb that opened it is not edited"
    );
}

#[test]
fn back_escape_reopen_and_pad_verb_correct_the_take() {
    let mut session = Session::new();
    session.contexts(&[EDITOR]);
    session.focus("editor");
    session.say("zebra back");
    session.press(ButtonName::East);
    session.say("zebra escape");
    session.escape();
    session.say("save it");
    session.press(ButtonName::North);
    session.say("bold it");
    session.press(ButtonName::North);
    let takes = session.takes();
    let number = |index: usize| takes.get(index).unwrap().0;
    assert_eq!(
        takes.get(3).unwrap().2,
        Outcome::Verb {
            verb: "bold it".into()
        }
    );
    assert_eq!(
        session.corrections(),
        vec![
            (number(0), Correction::Cancelled),
            (number(3), Correction::PadVerb { verb: "north".into() }),
        ],
        "north saves, as \"save it\" did, so only the take that made bold is corrected"
    );

    let Session {
        root,
        mut display,
        mut compositor,
        mut spoken,
    } = session;
    let path = root.path().join("speech.jsonl");
    with_window(&mut display, &mut compositor, false, |window| {
        say(window.compositor, &mut spoken, "zebra close");
        window.reopen();
    });
    let records = records(&lines(&path));
    let closed = takes_named(&records, "zebra close");
    assert_eq!(
        corrections(&records).last(),
        Some(&(closed, Correction::Reopened)),
        "{records:?}"
    );
}

#[test]
fn reopening_with_a_desktop_ending_corrects_the_original_take() {
    let mut session = Session::new();
    with_window(&mut session.display, &mut session.compositor, false, |window| {
        say(window.compositor, &mut session.spoken, "zebra close");
        window.commands.send(Command::Reopen("vault.desktop")).unwrap();
        window.await_ready();
    });
    let closed = takes_named(&session.records(), "zebra close");
    assert_eq!(session.corrections(), [(closed, Correction::Reopened)]);
}

#[test]
fn back_that_closes_an_overlay_is_no_correction() {
    let mut session = Session::new();
    session.contexts(&[EDITOR]);
    session.focus("editor");
    session.say("zebra one");
    session.compositor.handle(&Event::Button {
        name: ButtonName::Guide,
        state: ButtonState::Pressed,
    });
    session.compositor.handle(&Event::Tick {
        elapsed: Duration::from_millis(500),
    });
    session.compositor.handle(&Event::Button {
        name: ButtonName::Guide,
        state: ButtonState::Released,
    });
    assert!(
        session.compositor.system_menu().is_some(),
        "holding Guide opens the system menu"
    );
    session.press(ButtonName::East);
    assert!(session.compositor.system_menu().is_none(), "Back closes it");
    assert!(session.corrections().is_empty(), "{:?}", session.corrections());
}

#[test]
fn escape_while_an_overlay_is_open_is_no_correction() {
    let mut session = Session::new();
    session.contexts(&[EDITOR]);
    session.focus("editor");
    session.say("zebra one");
    session.compositor.handle(&Event::Button {
        name: ButtonName::Guide,
        state: ButtonState::Pressed,
    });
    session.compositor.handle(&Event::Tick {
        elapsed: Duration::from_millis(500),
    });
    session.compositor.handle(&Event::Button {
        name: ButtonName::Guide,
        state: ButtonState::Released,
    });
    assert!(
        session.compositor.system_menu().is_some(),
        "holding Guide opens the system menu"
    );
    session.escape();
    assert!(session.corrections().is_empty(), "{:?}", session.corrections());
}

#[test]
fn a_pad_button_running_the_global_verbs_action_is_no_correction() {
    let mut session = Session::new();
    session.contexts(&[
        EDITOR,
        "app_id = '*'\n[speech]\n'Save all' = { key = 's', mods = ['ctrl'] }\n",
    ]);
    session.focus("editor");
    session.say("save all");
    session.press(ButtonName::North);
    assert_eq!(
        session.takes().first().map(|take| take.2.clone()),
        Some(Outcome::Verb {
            verb: "save all".into()
        })
    );
    assert!(
        session.corrections().is_empty(),
        "north saves, as the global \"save all\" did: {:?}",
        session.corrections()
    );
}

#[test]
fn a_transcript_the_core_discards_is_no_take() {
    use tehuti_core::speech::SpeechInput;
    let mut session = Session::new();
    session.contexts(&[EDITOR]);
    session.focus("editor");
    for input in [
        SpeechInput::Available,
        SpeechInput::Press,
        SpeechInput::Release,
        SpeechInput::Cancel,
    ] {
        if input == SpeechInput::Release {
            session.compositor.handle(&Event::Tick {
                elapsed: Duration::from_millis(300),
            });
        }
        session.compositor.speech_input(input);
    }
    session.compositor.speech_input(SpeechInput::Transcript {
        session: 0,
        text: Text::new("save it".into()).unwrap(),
    });
    assert!(session.takes().is_empty(), "{:?}", session.records());
}

#[test]
fn take_numbers_stay_unique_when_pruning_fails() {
    let mut session = Session::new();
    session.focus("editor");
    session.say("zebra one");
    let Session { root, display, .. } = session;
    std::fs::create_dir(FileSink::rotated(&root.path().join("speech.jsonl"))).unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    let switch = root.path().join("modality-log");
    compositor.load_speech_log(&Store::new(switch), root.path().join("speech.jsonl"), 7);
    compositor.handle(&Event::Focus {
        app_id: Some("editor".into()),
        title: String::new(),
    });
    let mut spoken = 0;
    say(&mut compositor, &mut spoken, "zebra two");
    let numbers: Vec<u64> = takes(&records(&lines(&root.path().join("speech.jsonl"))))
        .into_iter()
        .map(|take| take.0)
        .collect();
    let mut unique = numbers.clone();
    unique.dedup();
    assert_eq!(numbers, unique, "a take number is never reused");
}

#[test]
fn pad_correction_uses_the_action_at_dispatch_before_context_reload() {
    let mut session = Session::new();
    session.contexts(&[EDITOR]);
    session.focus("editor");
    session.say("save it");
    session.contexts(&["app_id = 'editor'\n[buttons]\nnorth = { key = 's', mods = ['ctrl'] }\n[speech]\n'Save it' = { key = 'b', mods = ['ctrl'] }\n"]);
    session.press(ButtonName::North);
    assert!(session.corrections().is_empty(), "{:?}", session.records());
}

#[test]
fn pad_corrections_compare_actions_even_when_the_phrase_names_the_button() {
    let mut session = Session::new();
    session.contexts(&[
        "app_id = 'editor'\n[buttons]\nnorth = { key = 's' }\n[speech]\nnorth = { key = 'b' }\n",
    ]);
    session.focus("editor");
    session.say("north");
    session.press(ButtonName::North);
    assert_eq!(
        session.corrections(),
        vec![(1, Correction::PadVerb { verb: "north".into() })]
    );
}

#[test]
fn ordinary_client_escape_does_not_cancel_dictation_or_a_verb() {
    let mut session = Session::new();
    session.contexts(&[EDITOR]);
    session.focus("editor");
    session.say("keyboard");
    session.say("some words");
    session.press(ButtonName::East);
    session.escape();
    session.say("save it");
    session.escape();
    assert!(
        !session
            .corrections()
            .iter()
            .any(|(_, correction)| *correction == Correction::Cancelled),
        "{:?}",
        session.records()
    );
}

#[test]
fn verb_outcomes_name_the_matched_phrase_for_plural_and_template_matches() {
    let mut session = Session::new();
    session.contexts(&["app_id = 'editor'\n[speech]\n'Mark files' = { key = 'o' }\n'Count <number>' = { text = '{number}' }\n"]);
    session.focus("editor");
    session.say("mark file");
    session.say("count seven");
    let outcomes: Vec<_> = session.takes().into_iter().map(|take| take.2).collect();
    assert_eq!(
        outcomes,
        vec![
            Outcome::Verb {
                verb: "mark files".into()
            },
            Outcome::Verb {
                verb: "count <number>".into()
            },
        ]
    );
}

#[test]
fn a_prefix_verb_outcome_names_the_rule_instead_of_its_text_argument() {
    let mut session = Session::new();
    session.contexts(&["app_id = 'editor'\n[speech]\nSend = { text_after = true }\n"]);
    session.focus("editor");
    session.say("send a short message");
    assert_eq!(
        session.takes().first().unwrap().2,
        Outcome::Verb { verb: "send".into() }
    );
}

#[test]
fn stale_transcripts_leave_the_live_stop_snapshot_for_its_take() {
    use tehuti_core::speech::SpeechInput;
    let mut session = Session::new();
    session.contexts(&[EDITOR]);
    session.focus("editor");
    for input in [
        SpeechInput::Available,
        SpeechInput::Press,
        SpeechInput::Release,
        SpeechInput::Disconnected,
        SpeechInput::Press,
    ] {
        if input == SpeechInput::Release {
            session.compositor.handle(&Event::Tick {
                elapsed: Duration::from_millis(300),
            });
        }
        session.compositor.speech_input(input);
    }
    session.compositor.handle(&Event::Button {
        name: ButtonName::LeftTrigger,
        state: ButtonState::Pressed,
    });
    session.compositor.handle(&Event::Tick {
        elapsed: Duration::from_millis(300),
    });
    session.compositor.speech_input(SpeechInput::Release);
    session.compositor.speech_input(SpeechInput::Transcript {
        session: 0,
        text: Text::new("bold it".into()).unwrap(),
    });
    session.compositor.speech_input(SpeechInput::Transcript {
        session: 1,
        text: Text::new("save it".into()).unwrap(),
    });
    let takes = session.takes();
    assert_eq!(takes.len(), 1);
    let context = &takes.first().unwrap().1;
    assert!(context.decode_ms.is_some(), "{context:?}");
    assert!(
        context.held_buttons.contains(&"left_trigger".to_owned()),
        "{context:?}"
    );
}

#[test]
fn a_failed_decode_is_a_failed_take_without_a_transcript() {
    use tehuti_core::speech::{SpeechFailure, SpeechInput};
    let mut session = Session::new();
    session.focus("editor");
    for input in [SpeechInput::Available, SpeechInput::Press, SpeechInput::Release] {
        if input == SpeechInput::Release {
            session.compositor.handle(&Event::Tick {
                elapsed: Duration::from_millis(300),
            });
        }
        session.compositor.speech_input(input);
    }
    session.compositor.speech_input(SpeechInput::Failed {
        session: 0,
        reason: SpeechFailure::Transcription,
    });
    assert!(
        session.records().iter().any(|record| matches!(
            record,
            Record::Take {
                outcome: Outcome::Failed,
                transcript: None,
                transcript_skipped: None,
                ..
            }
        )),
        "{:?}",
        session.records()
    );
}

fn takes_named(records: &[Record], words: &str) -> u64 {
    records
        .iter()
        .find_map(|record| match record {
            Record::Take { take, transcript, .. } if transcript.as_deref() == Some(words) => Some(*take),
            Record::Take { .. } | Record::Correction { .. } => None,
        })
        .unwrap()
}

#[test]
fn secret_fields_write_a_skip_reason_without_the_transcript() {
    let Session {
        root,
        mut display,
        mut compositor,
        mut spoken,
    } = Session::new();
    with_window(&mut display, &mut compositor, true, |window| {
        window.pump_until(|served| served.on_screen_keyboard().password_field_active());
        say(window.compositor, &mut spoken, "hunter2 zebra password");
    });
    let lines = lines(&root.path().join("speech.jsonl"));
    let text = lines.join("\n");
    assert!(!text.contains("hunter2") && !text.contains("zebra"), "{text}");
    assert!(
        records(&lines).iter().any(|record| matches!(
            record,
            Record::Take {
                transcript: None,
                transcript_skipped: Some(SkipReason::SecretField),
                outcome: Outcome::Typed,
                ..
            }
        )),
        "{text}"
    );
    assert!(text.contains("\"transcript_skipped\":\"secret_field\""), "{text}");
}

#[test]
fn built_in_and_launcher_phrases_in_a_secret_field_write_no_words() {
    let Session {
        root,
        mut display,
        mut compositor,
        mut spoken,
    } = Session::new();
    with_window(&mut display, &mut compositor, true, |window| {
        window.pump_until(|served| served.on_screen_keyboard().password_field_active());
        for phrase in [
            "type zebraquartz",
            "open zebraquartz",
            "go to zebraquartz",
            "zebraquartz",
        ] {
            say(window.compositor, &mut spoken, phrase);
        }
    });
    let lines = lines(&root.path().join("speech.jsonl"));
    let text = lines.join("\n");
    assert!(!text.contains("zebraquartz"), "{text}");
    let takes = takes(&records(&lines));
    assert_eq!(takes.len(), 4);
    assert!(
        takes.iter().all(|(_, _, outcome)| *outcome == Outcome::Typed),
        "{text}"
    );
}

fn outcome_with_a_plugin_that_answers(method: &str) -> Outcome {
    use std::os::unix::fs::PermissionsExt as _;
    const PLUGIN: &str = r"#!/usr/bin/env python3
import json, sys
json.loads(sys.stdin.readline())
print(json.dumps({'jsonrpc': '2.0', 'id': 0, 'result': {'protocol_version': 0, 'encoding': 'json', 'events': ['speech']}}), flush=True)
for line in sys.stdin:
    message = json.loads(line)
    if 'id' in message and message.get('method') == 'METHOD':
        print(json.dumps({'jsonrpc': '2.0', 'id': message['id'], 'result': {'handled': True}}), flush=True)
";
    let directory = tempfile::tempdir().unwrap();
    let executable = directory.path().join("plugin.py");
    std::fs::write(&executable, PLUGIN.replace("METHOD", method)).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        directory.path().join("plugin.json"),
        serde_json::to_vec(&serde_json::json!({
            "id": "scribe", "executable": "plugin.py", "app_ids": ["notes"],
            "events": ["speech"], "start": "always", "permissions": []
        }))
        .unwrap(),
    )
    .unwrap();
    let mut session = Session::new();
    let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
    session
        .compositor
        .set_plugins(tehuti::plugins::install(&event_loop, directory.path(), |state| state).unwrap());
    session.focus("notes");
    let deadline = Instant::now().checked_add(Duration::from_secs(10)).unwrap();
    while session.compositor.initialized_plugins() == 0 {
        assert!(Instant::now() < deadline, "the plugin never initialized");
        event_loop
            .dispatch(Duration::from_millis(5), &mut session.compositor)
            .unwrap();
        session.compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(5),
        });
    }
    session.say("zebra quartz umbrella");
    let answer_deadline = Instant::now().checked_add(Duration::from_secs(10)).unwrap();
    while session.takes().is_empty() {
        assert!(Instant::now() < answer_deadline, "the take never settled");
        event_loop
            .dispatch(Duration::from_millis(5), &mut session.compositor)
            .unwrap();
        session.compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(5),
        });
    }
    let (_, _, outcome) = session.takes().pop().unwrap();
    outcome
}

#[test]
fn plugin_takes_record_the_plugin_outcome() {
    assert_eq!(
        outcome_with_a_plugin_that_answers("speech"),
        Outcome::Plugin {
            plugin: "scribe".into()
        }
    );
}

#[test]
fn a_plugin_that_never_answers_is_not_credited_with_the_take() {
    assert_eq!(outcome_with_a_plugin_that_answers("nothing"), Outcome::Failed);
}

fn start_modality(compositor: &mut Compositor, root: &Path) -> PathBuf {
    let path = root.join("modality.jsonl");
    compositor.set_modality_log(tehuti::modality_log::Recorder::start(
        FileSink::open(path.clone(), FileSink::DEFAULT_CAP_BYTES).unwrap(),
        Stamp {
            elapsed: compositor.start_time.elapsed(),
            unix_ms: 1,
        },
    ));
    path
}

fn finish_modality(compositor: &mut Compositor, path: &Path) -> Vec<tehuti::modality_log::SpeechOutcome> {
    drop(compositor.end_modality_log());
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter_map(|line| {
            match serde_json::from_str::<tehuti::modality_log::Line>(line)
                .unwrap()
                .record
            {
                tehuti::modality_log::Record::Speech { outcome, .. } => Some(outcome),
                tehuti::modality_log::Record::SessionStart
                | tehuti::modality_log::Record::SessionEnd
                | tehuti::modality_log::Record::Input { .. }
                | tehuti::modality_log::Record::Fallback { .. }
                | tehuti::modality_log::Record::GuideChord { .. }
                | tehuti::modality_log::Record::LevelChanged { .. }
                | tehuti::modality_log::Record::SurfaceOpened { .. } => None,
            }
        })
        .collect()
}

fn spoken_in_order(
    contexts: &[&str],
    said: &[&str],
) -> (Vec<tehuti::modality_log::SpeechOutcome>, Vec<Outcome>, String) {
    let mut session = Session::new();
    let path = start_modality(&mut session.compositor, session.root.path());
    session.contexts(contexts);
    session.focus("editor");
    for phrase in said {
        session.say(phrase);
    }
    let activity = finish_modality(&mut session.compositor, &path);
    let notice = session.compositor.visible_notice_text().unwrap_or_default();
    let outcomes = session
        .takes()
        .into_iter()
        .map(|(_, _, outcome)| outcome)
        .collect();
    (activity, outcomes, notice)
}

const ZOOMING: &str =
    "app_id = 'editor'\n[zoom]\nin = { key = 'equal', mods = ['ctrl'] }\n[buttons]\n[speech]\n";
const TYPING: &str =
    "app_id = 'editor'\nunmatched_speech = 'type'\n[buttons]\n[speech]\n'Save it' = { notify = 'saved' }\n";
const FUZZY: &str = "app_id = 'editor'\n[buttons]\n[speech]\n'Start Garden.' = { notify = 'garden' }\n[speech_matching]\nfuzzy = true\n";

type PhraseRow = (
    &'static str,
    Vec<&'static str>,
    Vec<&'static str>,
    Vec<tehuti::modality_log::SpeechOutcome>,
    Vec<Outcome>,
);

fn command_rows() -> Vec<PhraseRow> {
    use tehuti::modality_log::SpeechOutcome::Matched;
    let verb = |words: &str| Outcome::Verb { verb: words.into() };
    vec![
        (
            "built-in",
            vec![EDITOR],
            vec!["stack"],
            vec![Matched],
            vec![verb("stack")],
        ),
        (
            "context command",
            vec![EDITOR],
            vec!["save it"],
            vec![Matched],
            vec![verb("save it")],
        ),
        (
            "launcher",
            vec![EDITOR],
            vec!["open notes"],
            vec![Matched],
            vec![verb("open notes")],
        ),
        (
            "adjuster",
            vec![ZOOMING],
            vec!["zoom"],
            vec![Matched],
            vec![verb("zoom")],
        ),
        (
            "volume",
            vec![EDITOR],
            vec!["volume"],
            vec![Matched],
            vec![verb("volume")],
        ),
        (
            "opens an overlay",
            vec![EDITOR],
            vec!["keyboard"],
            vec![Matched],
            vec![verb("keyboard")],
        ),
        (
            "closes an overlay",
            vec![EDITOR],
            vec!["pop the hood", "pop the hood"],
            vec![Matched, Matched],
            vec![verb("pop the hood"), verb("pop the hood")],
        ),
    ]
}

fn unmatched_rows() -> Vec<PhraseRow> {
    use tehuti::modality_log::SpeechOutcome::{Dictated, Matched, Unmatched};
    let verb = |words: &str| Outcome::Verb { verb: words.into() };
    let unmatched = "zebra quartz umbrella";
    vec![
        (
            "unmatched, keyboard closed",
            vec![EDITOR],
            vec![unmatched],
            vec![Unmatched],
            vec![Outcome::Failed],
        ),
        (
            "unmatched, keyboard open",
            vec![EDITOR],
            vec!["keyboard", unmatched],
            vec![Matched, Dictated],
            vec![verb("keyboard"), Outcome::Typed],
        ),
        (
            "context typing",
            vec![TYPING],
            vec![unmatched],
            vec![Unmatched],
            vec![Outcome::Typed],
        ),
        (
            "fuzzy match",
            vec![FUZZY],
            vec!["start garden"],
            vec![Matched],
            vec![verb("start garden")],
        ),
        (
            "save this as",
            vec![EDITOR],
            vec!["save this as notes"],
            vec![Matched],
            vec![verb("save this as notes")],
        ),
        (
            "tab left with nothing mapped",
            vec![EDITOR],
            vec!["tab left"],
            vec![Matched],
            vec![verb("tab left")],
        ),
    ]
}

fn phrase_rows() -> Vec<PhraseRow> {
    [command_rows(), unmatched_rows()].concat()
}

#[test]
fn both_logs_write_what_each_kind_of_phrase_did() {
    for (name, contexts, said, activity, taken) in phrase_rows() {
        let (logged, outcomes, _) = spoken_in_order(&contexts, &said);
        assert_eq!(logged, activity, "{name}: activity log");
        assert_eq!(outcomes, taken, "{name}: speech log");
    }
}

#[test]
fn saying_save_this_as_is_carried_out_and_logged_as_a_command() {
    let (logged, outcomes, notice) = spoken_in_order(&[EDITOR], &["save this as notes"]);
    assert_eq!(notice, "NO FOCUSED WINDOW", "the destination was asked for");
    assert_eq!(logged, vec![tehuti::modality_log::SpeechOutcome::Matched]);
    assert_eq!(
        outcomes,
        vec![Outcome::Verb {
            verb: "save this as notes".into()
        }]
    );
}

#[test]
fn a_phrase_injected_without_a_take_writes_to_neither_log() {
    let mut session = Session::new();
    let path = start_modality(&mut session.compositor, session.root.path());
    session.contexts(&[EDITOR]);
    session.focus("editor");
    session.compositor.say(Text::new("save it".into()).unwrap());
    assert_eq!(finish_modality(&mut session.compositor, &path), vec![]);
    assert_eq!(session.takes(), vec![]);
}

const UNKNOWN: &str = "zebra quartz umbrella";
const MAIL: &str =
    "app_id = 'editor'\n[buttons]\n[speech]\n'Delete this mail' = { key = 'delete', confirm = true }\n";

fn open_question() -> tehuti_core::choice::Choice {
    use tehuti_core::choice::{Choice, Entry};
    Choice::yes_no("Approve?", Entry::new("Yes"), Entry::new("No"))
}

fn taken_outcomes(session: &Session) -> Vec<Outcome> {
    session
        .takes()
        .into_iter()
        .map(|(_, _, outcome)| outcome)
        .collect()
}

#[test]
fn a_phrase_an_open_question_swallows_is_unmatched_in_both_logs() {
    use tehuti::modality_log::SpeechOutcome::Unmatched;
    let mut session = Session::new();
    let path = start_modality(&mut session.compositor, session.root.path());
    session.contexts(&[EDITOR]);
    session.focus("editor");
    session.compositor.open_choice(open_question());
    assert!(
        session
            .compositor
            .choice()
            .is_some_and(tehuti_core::choice::Open::is_open)
    );
    session.say(UNKNOWN);
    assert_eq!(finish_modality(&mut session.compositor, &path), vec![Unmatched]);
    assert_eq!(taken_outcomes(&session), vec![Outcome::Failed]);
}

#[test]
fn a_phrase_the_update_confirmation_swallows_is_unmatched_in_both_logs() {
    use tehuti::modality_log::SpeechOutcome::{Matched, Unmatched};
    let mut session = Session::new();
    let path = start_modality(&mut session.compositor, session.root.path());
    session.contexts(&[EDITOR]);
    session.focus("editor");
    session
        .compositor
        .set_release_info(tehuti_core::update::ReleaseInfo {
            installed: Some("v1".into()),
            previous: None,
            available: Some("v2".into()),
        });
    session.say("update");
    session.press(ButtonName::South);
    assert!(session.compositor.update_state().confirmation().is_some());
    session.say(UNKNOWN);
    assert!(session.compositor.update_state().confirmation().is_some());
    assert_eq!(
        finish_modality(&mut session.compositor, &path),
        vec![Matched, Unmatched]
    );
    assert_eq!(
        taken_outcomes(&session),
        vec![
            Outcome::Verb {
                verb: "update".into()
            },
            Outcome::Failed
        ]
    );
}

#[test]
fn an_unknown_phrase_after_one_that_raised_a_question_is_unmatched_in_both_logs() {
    use tehuti::modality_log::SpeechOutcome::{Matched, Unmatched};
    let mut session = Session::new();
    let path = start_modality(&mut session.compositor, session.root.path());
    session.contexts(&[MAIL]);
    session.focus("editor");
    session.say("delete this mail");
    session.say(UNKNOWN);
    assert_eq!(
        finish_modality(&mut session.compositor, &path),
        vec![Matched, Unmatched]
    );
    assert_eq!(
        taken_outcomes(&session),
        vec![
            Outcome::Verb {
                verb: "delete this mail".into()
            },
            Outcome::Failed
        ]
    );
}

fn shipped_phrases() -> Vec<String> {
    let mut phrases: Vec<String> = tehuti_core::phrases::command_listing()
        .lines()
        .skip(1)
        .filter_map(|line| line.split('\t').nth(1))
        .flat_map(|cell| cell.split(", "))
        .map(|words| words.trim_end_matches(" (Norwegian)").replace("<name>", "notes"))
        .collect();
    phrases.extend(
        [
            "keyboard",
            "mouse mode",
            "stack",
            "type hello",
            "tab left",
            "tab right",
        ]
        .map(str::to_owned),
    );
    phrases
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listener {
    Absent,
    Takes,
    Declines,
}

enum Subject {
    Alone(Session, PathBuf),
    Listening(PluginRig),
}

impl Subject {
    fn new(listener: Listener, source: &str) -> Self {
        match listener {
            Listener::Absent => {
                let mut session = Session::new();
                let path = start_modality(&mut session.compositor, session.root.path());
                session.contexts(&[source]);
                session.focus("notes");
                Self::Alone(session, path)
            }
            Listener::Takes => Self::Listening(PluginRig::new(&["handled"], &[source])),
            Listener::Declines => Self::Listening(PluginRig::new(&["decline"], &[source])),
        }
    }

    fn session(&mut self) -> &mut Session {
        match self {
            Self::Alone(session, _) => session,
            Self::Listening(rig) => &mut rig.session,
        }
    }

    fn settled(&mut self, takes: usize) {
        if let Self::Listening(rig) = self {
            rig.wait_for_takes(takes);
        }
    }

    fn finish(self) -> (Vec<tehuti::modality_log::SpeechOutcome>, Vec<Outcome>) {
        match self {
            Self::Alone(mut session, path) => {
                let activity = finish_modality(&mut session.compositor, &path);
                (activity, taken_outcomes(&session))
            }
            Self::Listening(rig) => rig.finish(),
        }
    }
}

fn prepared_subject(
    listener: Listener,
    source: &str,
    columns: bool,
    keyboard: bool,
) -> Result<Subject, proptest::test_runner::TestCaseError> {
    let mut subject = Subject::new(listener, source);
    if columns {
        subject.session().press(ButtonName::Guide);
    }
    if keyboard {
        subject.session().say("keyboard");
        subject.settled(1);
        if !subject.session().compositor.on_screen_keyboard().is_open() {
            return Err(proptest::test_runner::TestCaseError::fail(
                "the keyboard did not open",
            ));
        }
    }
    Ok(subject)
}

fn without_words(outcome: Outcome) -> Outcome {
    match outcome {
        Outcome::Verb { .. } => Outcome::Verb { verb: String::new() },
        kept @ (Outcome::Plugin { .. } | Outcome::Typed | Outcome::Failed | Outcome::Dropped) => kept,
    }
}

fn shipped_expectation(
    preview: &tehuti_core::SpeechPreview,
    phrase: &str,
    columns: bool,
    keyboard: bool,
) -> (tehuti::modality_log::SpeechOutcome, Outcome) {
    use tehuti::modality_log::SpeechOutcome::{Dictated, Matched, Unmatched};
    use tehuti_core::SpeechPreview;
    let ran = Outcome::Verb { verb: String::new() };
    match preview {
        SpeechPreview::Types if keyboard => (Dictated, Outcome::Typed),
        SpeechPreview::Types if phrase.starts_with("type ") => (Matched, ran),
        SpeechPreview::Types => (Unmatched, Outcome::Typed),
        SpeechPreview::Runs(_) => (Matched, ran),
        SpeechPreview::Plugin(_) => (
            Matched,
            Outcome::Plugin {
                plugin: "scribe".into(),
            },
        ),
        SpeechPreview::Nothing if !keyboard && !columns && ["tab left", "tab right"].contains(&phrase) => {
            (Matched, ran)
        }
        SpeechPreview::Nothing => (Unmatched, Outcome::Failed),
    }
}

fn by_hand(
    mapped: bool,
    keyboard: bool,
    listener: Listener,
) -> (tehuti::modality_log::SpeechOutcome, Outcome) {
    use tehuti::modality_log::SpeechOutcome::{Dictated, Matched, Unmatched};
    if keyboard {
        (Dictated, Outcome::Typed)
    } else if listener == Listener::Takes {
        (
            Matched,
            Outcome::Plugin {
                plugin: "scribe".into(),
            },
        )
    } else if mapped {
        (Matched, Outcome::Verb { verb: String::new() })
    } else {
        (Unmatched, Outcome::Failed)
    }
}

const NEEDS_MORE_WORDS: [&str; 15] = [
    "open",
    "åpne",
    "work on",
    "work",
    "notes on",
    "notes off",
    "invoke",
    "type",
    "save this as",
    "workspace",
    "send to workspace",
    "send and stay to workspace",
    "send and stay workspace",
    "send and stay to",
    "send and stay",
];

fn in_a_plain_application(phrase: &str) -> (tehuti::modality_log::SpeechOutcome, Outcome) {
    use tehuti::modality_log::SpeechOutcome::{Matched, Unmatched};
    if NEEDS_MORE_WORDS.contains(&phrase) {
        (Unmatched, Outcome::Failed)
    } else {
        (Matched, Outcome::Verb { verb: String::new() })
    }
}

fn shipped_by_hand_or_preview(
    phrase: &str,
    source: &str,
    [mapped, columns, keyboard]: [bool; 3],
    listener: Listener,
) -> Result<(tehuti::modality_log::SpeechOutcome, Outcome), proptest::test_runner::TestCaseError> {
    let asked = if listener == Listener::Takes {
        Listener::Takes
    } else if mapped || columns || keyboard {
        Listener::Absent
    } else {
        return Ok(in_a_plain_application(phrase));
    };
    let mut oracle = prepared_subject(asked, source, columns, keyboard)?;
    let preview = tehuti_core::preview_speech(&oracle.session().compositor, phrase);
    Ok(shipped_expectation(&preview, phrase, columns, keyboard))
}

fn the_logs_after_saying(
    phrase: &str,
    generated: bool,
    [mapped, columns, keyboard]: [bool; 3],
    listener: Listener,
) -> Result<(), proptest::test_runner::TestCaseError> {
    use proptest::prelude::*;
    let escaped = phrase.replace('\\', "\\\\").replace('"', "\\\"");
    let source = if mapped {
        format!("app_id = 'notes'\n[buttons]\n[speech]\n\"{escaped}\" = {{ key = 'enter' }}\n")
    } else {
        "app_id = 'notes'\n[buttons]\n[speech]\n".to_owned()
    };
    let expected = if generated {
        by_hand(mapped, keyboard, listener)
    } else {
        shipped_by_hand_or_preview(phrase, &source, [mapped, columns, keyboard], listener)?
    };
    let mut subject = prepared_subject(listener, &source, columns, keyboard)?;
    subject.session().say(phrase);
    let lines = usize::from(keyboard).saturating_add(1);
    subject.settled(lines);
    let (activity, taken) = subject.finish();
    prop_assert_eq!(
        activity.len(),
        lines,
        "one activity line for the phrase: {:?}",
        activity
    );
    prop_assert_eq!(
        taken.len(),
        lines,
        "one speech-log line for the phrase: {:?}",
        taken
    );
    let (activity_line, speech_line) = (activity.last().copied(), taken.last().cloned());
    prop_assert_eq!(activity_line, Some(expected.0), "activity log for {:?}", phrase);
    if generated && matches!(expected.1, Outcome::Verb { .. }) {
        prop_assert_eq!(
            speech_line,
            Some(Outcome::Verb { verb: phrase.into() }),
            "{:?}",
            phrase
        );
    } else {
        prop_assert_eq!(
            speech_line.map(without_words),
            Some(expected.1),
            "speech log for {:?}",
            phrase
        );
    }
    Ok(())
}

#[test]
fn the_log_records_what_the_dispatcher_did() {
    use proptest::{prelude::*, test_runner::TestRunner};

    let shipped = shipped_phrases();
    for phrase in &shipped {
        the_logs_after_saying(phrase, false, [false, false, false], Listener::Absent)
            .unwrap_or_else(|failure| panic!("shipped phrase {phrase:?}: {failure}"));
    }
    let vocabulary = [
        "zebra", "quartz", "umbrella", "lantern", "velvet", "orchid", "marble", "pebble",
    ];
    let phrase = prop_oneof![
        prop::sample::select(shipped.clone()).prop_map(|phrase| (phrase, false)),
        (prop::sample::select(vocabulary.to_vec()), "( [a-z]{1,10}){0,3}")
            .prop_map(|(first, rest)| (format!("{first}{rest}"), true)),
    ];
    let listener = prop::sample::select(vec![Listener::Absent, Listener::Takes, Listener::Declines]);
    TestRunner::new(ProptestConfig::with_cases(36))
        .run(
            &(phrase, any::<[bool; 3]>(), listener),
            |((phrase, generated), switches, listener)| {
                prop_assume!(!generated || !shipped.contains(&phrase));
                the_logs_after_saying(&phrase, generated, switches, listener)
            },
        )
        .unwrap();
}

const NOTES: &str = "app_id = 'notes'\n[buttons]\n[speech]\n'other phrase' = { notify = 'other' }\n";
const NOTES_TYPING: &str = "app_id = 'notes'\nunmatched_speech = 'type'\n[buttons]\n[speech]\n";
const NOTES_MAPPED: &str =
    "app_id = 'notes'\n[buttons]\n[speech]\n'zebra quartz umbrella' = { notify = 'fallback' }\n";

struct ModelChoice(&'static str);

impl Transport for ModelChoice {
    fn post(&self, _: &ApiKey, _: &str, _: Duration) -> std::io::Result<String> {
        Ok(serde_json::json!({
            "answers": {"command": {"choice": self.0, "confidence": 0.95, "probabilities": {}}}
        })
        .to_string())
    }
}

fn model_session(choice: &'static str) -> (Session, PathBuf, mpsc::Receiver<Reply>) {
    let mut session = Session::new();
    session.contexts(&[NOTES]);
    session.focus("notes");
    let path = start_modality(&mut session.compositor, session.root.path());
    let opt_in = OptIn::stored_at(Store::new(session.root.path().join("resolver")));
    opt_in.set(true).unwrap();
    let resolver = Resolver::new(ModelChoice(choice), ApiKey::new("key".into()));
    let (sender, replies) = mpsc::channel();
    let worker = Worker::spawn(resolver, move |reply| sender.send(reply).is_ok()).unwrap();
    session
        .compositor
        .set_speech_resolver(Link::new(worker, opt_in, None));
    (session, path, replies)
}

#[test]
fn a_command_the_model_chose_is_logged_as_the_command_it_ran() {
    use tehuti::modality_log::SpeechOutcome::Matched;

    let (mut session, path, replies) = model_session("other phrase");
    session.say(UNKNOWN);
    session.compositor.handle(&Event::Tick {
        elapsed: Duration::from_millis(5),
    });
    let reply = replies.recv_timeout(Duration::from_secs(5)).unwrap();
    session.compositor.resolver_replied(&reply);
    assert_eq!(session.compositor.visible_notice_text().as_deref(), Some("other"));
    assert_eq!(finish_modality(&mut session.compositor, &path), vec![Matched]);
    assert!(matches!(
        session.records().as_slice(),
        [Record::Take { transcript: Some(words), outcome: Outcome::Verb { verb }, .. }]
            if words == UNKNOWN && verb == "other phrase"
    ));
}

#[test]
fn a_phrase_the_model_leaves_alone_is_logged_as_unmatched() {
    use tehuti::modality_log::SpeechOutcome::{Matched, Unmatched};

    for scenario in ["declined", "late", "replaced"] {
        let choice = if scenario == "declined" {
            "no command fits"
        } else {
            "other phrase"
        };
        let (mut session, path, replies) = model_session(choice);
        session.say(UNKNOWN);
        session.compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(5),
        });
        assert!(session.takes().is_empty(), "{scenario}");
        let reply = replies.recv_timeout(Duration::from_secs(5)).unwrap();
        if scenario == "late" {
            session.compositor.abandon_stale_resolver(
                Instant::now().checked_add(Duration::from_secs(2)).unwrap(),
                Duration::from_secs(1),
            );
        } else if scenario == "replaced" {
            session.say("velvet lantern marble");
        }
        session.compositor.resolver_replied(&reply);
        if scenario == "replaced" {
            assert_eq!(taken_outcomes(&session), vec![Outcome::Failed]);
            let newer = replies.recv_timeout(Duration::from_secs(5)).unwrap();
            session.compositor.resolver_replied(&newer);
            assert_eq!(
                finish_modality(&mut session.compositor, &path),
                vec![Unmatched, Matched]
            );
            assert_eq!(
                taken_outcomes(&session),
                vec![
                    Outcome::Failed,
                    Outcome::Verb {
                        verb: "other phrase".into()
                    }
                ]
            );
        } else {
            assert_eq!(
                finish_modality(&mut session.compositor, &path),
                vec![Unmatched],
                "{scenario}"
            );
            assert_eq!(taken_outcomes(&session), vec![Outcome::Failed], "{scenario}");
        }
    }
}

impl Session {
    fn say_before_the_first_is_written(&mut self, first: &str, second: &str) {
        use tehuti_core::speech::SpeechInput;

        self.compositor.speech_input(SpeechInput::Available);
        for _ in 0..2 {
            self.compositor.speech_input(SpeechInput::Press);
            self.compositor.handle(&Event::Tick {
                elapsed: Duration::from_millis(300),
            });
            self.compositor.speech_input(SpeechInput::Release);
        }
        for text in [first, second] {
            self.compositor.speech_input(SpeechInput::Transcript {
                session: self.spoken,
                text: Text::new(text.into()).unwrap(),
            });
            self.spoken = self.spoken.saturating_add(1);
        }
    }
}

#[test]
fn a_newer_phrase_keeps_its_own_line_while_an_older_one_is_held() {
    use tehuti::modality_log::SpeechOutcome::{Matched, Unmatched};

    for newer in ["other phrase", "velvet lantern marble"] {
        let (mut session, path, replies) = model_session("other phrase");
        session.say_before_the_first_is_written(UNKNOWN, newer);
        for _ in 0..2 {
            if let Ok(reply) = replies.recv_timeout(Duration::from_secs(1)) {
                session.compositor.resolver_replied(&reply);
            }
        }
        assert_eq!(
            finish_modality(&mut session.compositor, &path),
            vec![Unmatched, Matched],
            "{newer}"
        );
        assert_eq!(
            taken_outcomes(&session),
            vec![
                Outcome::Failed,
                Outcome::Verb {
                    verb: "other phrase".into()
                }
            ],
            "{newer}"
        );
    }
}

#[test]
fn a_held_phrase_is_logged_when_the_focus_moves_or_the_session_ends() {
    use tehuti::modality_log::SpeechOutcome::Unmatched;

    for focus_moves in [true, false] {
        let (mut session, path, _replies) = model_session("other phrase");
        session.say(UNKNOWN);
        assert!(session.compositor.speech_resolver_waiting(), "held");
        if focus_moves {
            session.focus("elsewhere");
        }
        assert_eq!(
            finish_modality(&mut session.compositor, &path),
            vec![Unmatched],
            "focus moves {focus_moves}"
        );
        assert_eq!(
            taken_outcomes(&session),
            vec![Outcome::Failed],
            "focus moves {focus_moves}"
        );
    }
}

fn write_plugin(replies: &[&str]) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt as _;
    const PLUGIN: &str = r"#!/usr/bin/env python3
import json, sys, time
from pathlib import Path
root = Path(__file__).parent
replies = REPLIES
count = 0
json.loads(sys.stdin.readline())
print(json.dumps({'jsonrpc': '2.0', 'id': 0, 'result': {'protocol_version': 0, 'encoding': 'json', 'events': ['speech']}}), flush=True)
for line in sys.stdin:
    message = json.loads(line)
    if 'id' in message and message.get('method') == 'speech':
        kind = replies[min(count, len(replies) - 1)]
        count += 1
        if kind.startswith('late_'):
            kind = kind[5:]
            while not (root / 'gate').exists():
                time.sleep(0.01)
        if kind == 'handled':
            print(json.dumps({'jsonrpc': '2.0', 'id': message['id'], 'result': {'handled': True}}), flush=True)
        elif kind == 'decline':
            print(json.dumps({'jsonrpc': '2.0', 'id': message['id'], 'result': []}), flush=True)
";
    let directory = tempfile::tempdir().unwrap();
    let executable = directory.path().join("plugin.py");
    std::fs::write(
        &executable,
        PLUGIN.replace("REPLIES", &serde_json::to_string(replies).unwrap()),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        directory.path().join("plugin.json"),
        serde_json::to_vec(&serde_json::json!({
            "id": "scribe", "executable": "plugin.py", "app_ids": ["notes"],
            "events": ["speech"], "start": "always", "permissions": []
        }))
        .unwrap(),
    )
    .unwrap();
    directory
}

struct PluginRig {
    session: Session,
    event_loop: smithay::reexports::calloop::EventLoop<'static, Compositor>,
    directory: tempfile::TempDir,
    modality: PathBuf,
}

impl PluginRig {
    fn new(replies: &[&str], contexts: &[&str]) -> Self {
        let directory = write_plugin(replies);
        let mut session = Session::new();
        let modality = start_modality(&mut session.compositor, session.root.path());
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        session
            .compositor
            .set_plugins(tehuti::plugins::install(&event_loop, directory.path(), |state| state).unwrap());
        session.contexts(contexts);
        session.focus("notes");
        let deadline = Instant::now().checked_add(Duration::from_secs(10)).unwrap();
        while session.compositor.initialized_plugins() == 0 {
            assert!(Instant::now() < deadline, "the plugin never initialized");
            event_loop
                .dispatch(Duration::from_millis(5), &mut session.compositor)
                .unwrap();
            session.compositor.handle(&Event::Tick {
                elapsed: Duration::from_millis(5),
            });
        }
        Self {
            session,
            event_loop,
            directory,
            modality,
        }
    }

    fn pump(&mut self) {
        self.event_loop
            .dispatch(Duration::from_millis(5), &mut self.session.compositor)
            .unwrap();
        self.session.compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(5),
        });
    }

    fn wait_for_takes(&mut self, count: usize) {
        let deadline = Instant::now().checked_add(Duration::from_secs(10)).unwrap();
        while self.session.takes().len() < count {
            assert!(Instant::now() < deadline, "the takes never settled");
            self.pump();
        }
    }

    fn open_gate(&self) {
        std::fs::write(self.directory.path().join("gate"), "open").unwrap();
    }

    fn finish(mut self) -> (Vec<tehuti::modality_log::SpeechOutcome>, Vec<Outcome>) {
        let activity = finish_modality(&mut self.session.compositor, &self.modality);
        let outcomes = self
            .session
            .takes()
            .into_iter()
            .map(|(_, _, outcome)| outcome)
            .collect();
        (activity, outcomes)
    }
}

#[test]
fn both_logs_write_what_a_plugin_did_with_a_phrase() {
    use tehuti::modality_log::SpeechOutcome::{Matched, Unmatched};
    let unmatched = "zebra quartz umbrella";
    let mapped = Outcome::Verb {
        verb: unmatched.into(),
    };
    let rows = [
        (
            "takes",
            "handled",
            NOTES,
            vec![Matched],
            vec![Outcome::Plugin {
                plugin: "scribe".into(),
            }],
        ),
        (
            "declines with a fallback",
            "decline",
            NOTES_MAPPED,
            vec![Matched],
            vec![mapped],
        ),
        (
            "declines without a fallback",
            "decline",
            NOTES,
            vec![Unmatched],
            vec![Outcome::Failed],
        ),
        (
            "stays silent",
            "silent",
            NOTES,
            vec![Unmatched],
            vec![Outcome::Failed],
        ),
        (
            "declines and leaves the context to type",
            "decline",
            NOTES_TYPING,
            vec![Unmatched],
            vec![Outcome::Typed],
        ),
    ];
    for (name, reply, context, activity, taken) in rows {
        let mut rig = PluginRig::new(&[reply], &[context]);
        rig.session.say(unmatched);
        if reply == "silent" {
            rig.pump();
            rig.session.compositor.handle(&Event::Tick {
                elapsed: tehuti_core::plugin::SPEECH_BUDGET.saturating_add(Duration::from_secs(1)),
            });
        }
        rig.wait_for_takes(1);
        let (logged, outcomes) = rig.finish();
        assert_eq!(logged, activity, "{name}: activity log");
        assert_eq!(outcomes, taken, "{name}: speech log");
    }
}

#[test]
fn a_keyboard_opened_while_a_plugin_thinks_does_not_turn_an_empty_decline_into_typing() {
    use tehuti::modality_log::SpeechOutcome::{Matched, Unmatched};
    let mut rig = PluginRig::new(&["late_decline"], &[NOTES]);
    rig.session.say("zebra quartz umbrella");
    rig.session.say("keyboard");
    assert!(rig.session.compositor.on_screen_keyboard().is_open());
    rig.open_gate();
    rig.wait_for_takes(2);
    let (logged, outcomes) = rig.finish();
    assert_eq!(logged, vec![Matched, Unmatched]);
    assert_eq!(
        outcomes,
        vec![
            Outcome::Verb {
                verb: "keyboard".into()
            },
            Outcome::Failed
        ]
    );
}

#[test]
fn identical_phrases_settle_each_with_their_own_outcome() {
    use tehuti::modality_log::SpeechOutcome::{Matched, Unmatched};
    let phrase = "zebra quartz umbrella";
    for admitted_first in [true, false] {
        let mut rig = PluginRig::new(&["late_handled", "late_decline"], &[NOTES]);
        if admitted_first {
            rig.session.say(phrase);
            rig.session.compositor.say(Text::new(phrase.into()).unwrap());
        } else {
            rig.session.compositor.say(Text::new(phrase.into()).unwrap());
            rig.session.say(phrase);
        }
        rig.pump();
        rig.open_gate();
        rig.wait_for_takes(1);
        for _ in 0..40 {
            rig.pump();
        }
        let (logged, outcomes) = rig.finish();
        let (activity, taken) = if admitted_first {
            (
                vec![Matched],
                vec![Outcome::Plugin {
                    plugin: "scribe".into(),
                }],
            )
        } else {
            (vec![Unmatched], vec![Outcome::Failed])
        };
        assert_eq!(logged, activity, "admitted first = {admitted_first}");
        assert_eq!(outcomes, taken, "admitted first = {admitted_first}");
    }
}

type GroupSummary = (Option<String>, Vec<(Option<String>, u64)>);

#[test]
fn corrected_transcripts_are_ranked_within_each_context() {
    let mut session = Session::new();
    session.contexts(&[EDITOR]);
    session.focus("editor");
    session.say("save it");
    session.press(ButtonName::East);
    session.say("keyboard");
    session.say("hello wold");
    session.press(ButtonName::South);
    session.press(ButtonName::South);
    session.press(ButtonName::East);
    session.say("zebra quiet");
    session.focus("browser");
    session.say("go back");
    session.press(ButtonName::East);
    let built = report::build(&report::parse(&lines(&session.path()).join("\n")).0, 0);
    let summary: Vec<GroupSummary> = built
        .groups
        .iter()
        .map(|group| {
            (
                group.app_id.clone(),
                group
                    .ranked
                    .iter()
                    .map(|ranked| (ranked.transcript.clone(), ranked.corrections))
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (
                Some("editor".into()),
                vec![(Some("hello wold".into()), 1), (Some("save it".into()), 1)]
            ),
            (Some("browser".into()), vec![(Some("go back".into()), 1)]),
        ]
    );
    let text = report::render(&built, 10);
    assert!(text.contains("Writing"), "{text}");
    assert!(text.find("hello wold") < text.find("go back"), "{text}");
}

#[test]
fn old_takes_are_pruned_after_the_retention_days() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("speech.jsonl");
    let setting = Store::new(root.path().join("modality-log-retention-days"));
    assert_eq!(speech_log::retention_days(&setting), 7, "seven days by default");
    std::fs::write(root.path().join("modality-log-retention-days"), "3\n").unwrap();
    let days = speech_log::retention_days(&setting);
    assert_eq!(days, 3);
    let now = DAY_MS.saturating_mul(100);
    let mut log = TakeLog::new(
        FileSink::open_private(path.clone(), FileSink::DEFAULT_CAP_BYTES).unwrap(),
        1,
    );
    for (age_days, words) in [
        (5_u64, "old words"),
        (4, "older than three"),
        (2, "recent words"),
        (0, "today"),
    ] {
        let said_at = now.saturating_sub(age_days.saturating_mul(DAY_MS));
        let _: u64 = log.take(
            speech_log::Context::default(),
            Outcome::Typed,
            speech_log::Said {
                transcript: Some(words),
                secret_field: false,
                resolved_action: None,
            },
            false,
            Stamp {
                elapsed: Duration::from_millis(said_at),
                unix_ms: said_at,
            },
        );
    }
    drop(log.into_sink());
    let next = speech_log::prune(&path, days, now).unwrap();
    assert_eq!(next, 5, "numbering continues after the pruned takes");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        !text.contains("old words") && !text.contains("older than three"),
        "{text}"
    );
    assert!(text.contains("recent words") && text.contains("today"), "{text}");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "the pruned file stays private");
}

#[test]
fn the_speech_log_records_a_tool_word_as_a_verb() {
    let mut session = Session::new();
    session.focus("editor");
    session.say("mouse mode");
    assert_eq!(
        session.takes().first().map(|take| take.2.clone()),
        Some(Outcome::Verb {
            verb: "mouse mode".into(),
        }),
        "{:?}",
        session.records()
    );
}

struct Window<'session> {
    display: &'session mut Display<Compositor>,
    compositor: &'session mut Compositor,
    commands: mpsc::Sender<Command>,
    ready: mpsc::Receiver<()>,
}

enum Command {
    Reopen(&'static str),
    Stop,
}

impl Window<'_> {
    fn pump(&mut self) {
        let _dispatched = self.display.dispatch_clients(self.compositor).unwrap();
        self.compositor.handle(&Event::Tick {
            elapsed: Duration::from_millis(1),
        });
        self.compositor.space.refresh();
        self.display.flush_clients().unwrap();
        thread::sleep(Duration::from_millis(1));
    }

    fn pump_until(&mut self, done: impl Fn(&Compositor) -> bool) {
        let deadline = Instant::now().checked_add(Duration::from_secs(20)).unwrap();
        while !done(self.compositor) {
            assert!(Instant::now() < deadline, "the client timed out");
            self.pump();
        }
    }

    fn await_ready(&mut self) {
        let deadline = Instant::now().checked_add(Duration::from_secs(20)).unwrap();
        while self.ready.try_recv().is_err() {
            assert!(Instant::now() < deadline, "the client timed out");
            self.pump();
        }
        for _ in 0..20 {
            self.pump();
        }
    }

    fn reopen(&mut self) {
        self.commands.send(Command::Reopen("vault")).unwrap();
        self.await_ready();
    }
}

fn with_window(
    display: &mut Display<Compositor>,
    compositor: &mut Compositor,
    password: bool,
    body: impl FnOnce(&mut Window<'_>),
) {
    let (server, stream) = UnixStream::pair().unwrap();
    let _client = display
        .handle()
        .insert_client(server, Arc::new(ClientState::default()))
        .unwrap();
    let (ready_sender, ready) = mpsc::channel();
    let (commands, received) = mpsc::channel();
    let thread = thread::spawn(move || client(stream, password, &ready_sender, &received));
    let mut window = Window {
        display,
        compositor,
        commands,
        ready,
    };
    window.await_ready();
    body(&mut window);
    window.commands.send(Command::Stop).unwrap();
    let deadline = Instant::now().checked_add(Duration::from_secs(20)).unwrap();
    while !thread.is_finished() {
        assert!(Instant::now() < deadline, "the client did not stop");
        window.pump();
    }
    thread.join().unwrap();
}

#[derive(Default)]
struct App {
    configured: Option<u32>,
    password: bool,
}

struct Toplevel {
    surface: WlSurface,
    xdg: XdgSurface,
    role: XdgToplevel,
}

fn open(
    compositor: &WlCompositor,
    wm_base: &XdgWmBase,
    queue: &mut wayland_client::EventQueue<App>,
    app: &mut App,
    app_id: &str,
) -> Toplevel {
    let handle = queue.handle();
    let surface = compositor.create_surface(&handle, ());
    let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
    let toplevel = xdg.get_toplevel(&handle, ());
    toplevel.set_title("Vault".into());
    toplevel.set_app_id("vault-opening".into());
    surface.commit();
    let _initial = queue.roundtrip(app).unwrap();
    toplevel.set_app_id(app_id.into());
    for _ in 0..20 {
        let _events = queue.roundtrip(app).unwrap();
        if let Some(serial) = app.configured.take() {
            xdg.ack_configure(serial);
        }
    }
    Toplevel {
        surface,
        xdg,
        role: toplevel,
    }
}

fn client(stream: UnixStream, password: bool, ready: &mpsc::Sender<()>, commands: &mpsc::Receiver<Command>) {
    let connection = Connection::from_socket(stream).unwrap();
    let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
    let handle = queue.handle();
    let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
    let wm_base: XdgWmBase = globals.bind(&handle, 1..=1, ()).unwrap();
    let seat: WlSeat = globals.bind(&handle, 1..=1, ()).unwrap();
    let _keyboard = seat.get_keyboard(&handle, ());
    let mut app = App {
        password,
        ..App::default()
    };
    if password {
        let manager: ZwpTextInputManagerV3 = globals.bind(&handle, 1..=1, ()).unwrap();
        let _input = manager.get_text_input(&seat, &handle, ());
    }
    let mut window = open(&compositor, &wm_base, &mut queue, &mut app, "vault");
    ready.send(()).unwrap();
    loop {
        match commands.try_recv() {
            Ok(Command::Stop) | Err(mpsc::TryRecvError::Disconnected) => break,
            Ok(Command::Reopen(app_id)) => {
                window.role.destroy();
                window.xdg.destroy();
                window.surface.destroy();
                let _events = queue.roundtrip(&mut app).unwrap();
                window = open(&compositor, &wm_base, &mut queue, &mut app, app_id);
                ready.send(()).unwrap();
            }
            Err(mpsc::TryRecvError::Empty) => {
                let _events = queue.roundtrip(&mut app).unwrap();
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for App {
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
impl Dispatch<XdgWmBase, ()> for App {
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
impl Dispatch<XdgSurface, ()> for App {
    fn event(
        app: &mut Self,
        _: &XdgSurface,
        event: xdg_surface::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            app.configured = Some(serial);
        }
    }
}
impl Dispatch<ZwpTextInputV3, ()> for App {
    fn event(
        app: &mut Self,
        input: &ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, zwp_text_input_v3::Event::Enter { .. }) && app.password {
            input.enable();
            input.set_content_type(
                zwp_text_input_v3::ContentHint::empty(),
                zwp_text_input_v3::ContentPurpose::Password,
            );
            input.commit();
        }
    }
}
delegate_noop!(App: ignore XdgToplevel);
delegate_noop!(App: ignore WlSurface);
delegate_noop!(App: ignore WlCompositor);
delegate_noop!(App: ignore WlSeat);
delegate_noop!(App: ignore WlKeyboard);
delegate_noop!(App: ignore ZwpTextInputManagerV3);
