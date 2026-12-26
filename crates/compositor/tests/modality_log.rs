#![cfg(test)]

mod modality_log {
    use smithay::{input::keyboard::Keycode, reexports::wayland_server::Display};
    use tehuti::{
        modality_log::{FileSink, KeyClass, Line, Modality, Record, Recorder, SpeechOutcome, Stamp, report},
        state::Compositor,
    };
    use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

    const KEY_LEFTCTRL: u32 = 29;
    const KEY_S: u32 = 31;
    const KEY_Q: u32 = 16;
    const SPOKEN: &str = "zebra quartz umbrella";

    fn tap(compositor: &mut Compositor, code: u32) {
        for pressed in [true, false] {
            compositor.host_key(Keycode::new(code.saturating_add(8)), pressed);
        }
    }

    fn logged(
        compositor: &mut Compositor,
        path: &std::path::Path,
    ) -> Result<Vec<Record>, Box<dyn core::error::Error>> {
        compositor.set_modality_log(Recorder::start(
            FileSink::open(path.to_path_buf(), FileSink::DEFAULT_CAP_BYTES)?,
            Stamp {
                elapsed: compositor.start_time.elapsed(),
                unix_ms: 1,
            },
        ));
        compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        compositor.host_key(Keycode::new(KEY_LEFTCTRL + 8), true);
        tap(compositor, KEY_S);
        compositor.host_key(Keycode::new(KEY_LEFTCTRL + 8), false);
        compositor.controller_input(tehuti_core::controller::Input::Event(Event::Button {
            name: ButtonName::South,
            state: ButtonState::Pressed,
        }));
        compositor.speech_input(tehuti_core::speech::SpeechInput::Transcript {
            session: 1,
            text: Text::new(SPOKEN.into())?,
        });
        tap(compositor, KEY_Q);
        drop(compositor.end_modality_log());
        let text = std::fs::read_to_string(path)?;
        assert!(
            !text.contains("zebra") && !text.contains("quartz"),
            "transcript text leaked: {text}"
        );
        Ok(text
            .lines()
            .map(serde_json::from_str::<Line>)
            .map(|line| line.map(|parsed| parsed.record))
            .collect::<Result<_, _>>()?)
    }

    #[test]
    fn a_session_logs_modality_key_class_and_fallback_without_text() -> Result<(), Box<dyn core::error::Error>>
    {
        let root = tempfile::tempdir()?;
        let path = root.path().join("modality.jsonl");
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        let records = logged(&mut compositor, &path)?;
        let editor = Some("editor".to_owned());
        for expected in [
            Record::SessionStart,
            Record::Input {
                modality: Modality::Keyboard,
                app_id: editor.clone(),
                key_class: Some(KeyClass::Shortcut),
            },
            Record::Input {
                modality: Modality::Pad,
                app_id: editor.clone(),
                key_class: None,
            },
            Record::Speech {
                outcome: SpeechOutcome::Unmatched,
                app_id: editor.clone(),
            },
            Record::Input {
                modality: Modality::Keyboard,
                app_id: editor.clone(),
                key_class: Some(KeyClass::TextEntry),
            },
            Record::SessionEnd,
        ] {
            assert!(records.contains(&expected), "missing {expected:?} in {records:?}");
        }
        assert!(
            records.iter().any(|record| matches!(
                record,
                Record::Fallback { app_id, key_class: KeyClass::TextEntry, .. } if *app_id == editor
            )),
            "{records:?}"
        );
        let (lines, skipped) = report::parse(&report::read_log(&path)?);
        let text = report::render(&report::build(&lines, skipped), 5);
        assert!(text.contains("editor") && text.contains("shortcut"), "{text}");
        Ok(())
    }

    const SIDECAR: &str = r"import sys,json
print(json.dumps({'ready':True}),flush=True)
for line in sys.stdin:
 command=json.loads(line)
 if 'stop' in command:
  print(json.dumps({'session':command['stop'],'text':'keyboard'}),flush=True)
";

    fn pump_until(compositor: &mut Compositor, done: fn(&Compositor) -> bool) -> bool {
        for _ in 0..1000 {
            if done(compositor) {
                return true;
            }
            std::thread::sleep(core::time::Duration::from_millis(5));
            compositor.handle(&Event::Tick {
                elapsed: core::time::Duration::from_millis(5),
            });
        }
        false
    }

    #[test]
    fn a_transcript_from_the_microphone_is_counted_and_credited_with_the_keyboard()
    -> Result<(), Box<dyn core::error::Error>> {
        use tehuti_core::speech::SpeechInput;
        let root = tempfile::tempdir()?;
        let path = root.path().join("modality.jsonl");
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.set_speech(tehuti::speech::SpeechProcess::new(vec![
            "python3".into(),
            "-u".into(),
            "-c".into(),
            SIDECAR.into(),
        ]));
        compositor.set_modality_log(Recorder::start(
            FileSink::open(path.clone(), FileSink::DEFAULT_CAP_BYTES)?,
            Stamp {
                elapsed: compositor.start_time.elapsed(),
                unix_ms: 1,
            },
        ));
        assert!(
            pump_until(&mut compositor, Compositor::speech_ready),
            "sidecar ready"
        );
        compositor.speech_input(SpeechInput::Press);
        compositor.speech_input(SpeechInput::Release);
        assert!(
            pump_until(&mut compositor, |compositor| compositor
                .on_screen_keyboard()
                .is_open()),
            "the spoken phrase opens the keyboard"
        );
        drop(compositor.end_modality_log());
        let records = std::fs::read_to_string(&path)?
            .lines()
            .map(|line| serde_json::from_str::<Line>(line).map(|parsed| parsed.record))
            .collect::<Result<Vec<_>, _>>()?;
        let spoken = records
            .iter()
            .filter(|record| matches!(record, Record::Speech { .. }))
            .count();
        assert_eq!(spoken, 1, "{records:?}");
        assert!(
            records.iter().any(|record| matches!(
                record,
                Record::SurfaceOpened {
                    modality: Modality::Voice,
                    ..
                }
            )),
            "{records:?}"
        );
        Ok(())
    }

    #[test]
    fn without_a_log_nothing_is_written() -> Result<(), Box<dyn core::error::Error>> {
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        tap(&mut compositor, KEY_Q);
        assert!(compositor.end_modality_log().is_none(), "no log was started");
        Ok(())
    }
    fn settings_press(compositor: &mut Compositor, name: ButtonName) {
        for state in [ButtonState::Released, ButtonState::Pressed] {
            compositor.handle(&Event::Button { name, state });
        }
    }

    fn focus_modality_row(compositor: &mut Compositor) -> Result<(), Box<dyn core::error::Error>> {
        compositor.handle(&Event::Speech {
            text: Text::new("Pop the hood.".into())?,
        });
        settings_press(compositor, ButtonName::DpadDown);
        settings_press(compositor, ButtonName::South);
        settings_press(compositor, ButtonName::DpadDown);
        assert_eq!(
            compositor.settings().input.focus.row,
            tehuti_core::dispatch::InputSettings::MODALITY_LOG_ROW
        );
        Ok(())
    }

    #[test]
    fn settings_stop_local_logging_immediately_and_keep_it_off_after_restart()
    -> Result<(), Box<dyn core::error::Error>> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("modality.jsonl");
        let switch = root.path().join("modality-log");
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.use_driver_clock();
        compositor.load_modality_log(
            tehuti::display_mode_store::Store::new(switch.clone()),
            path.clone(),
        );
        assert!(compositor.settings().modality_log);
        tap(&mut compositor, KEY_Q);
        let text = std::fs::read_to_string(&path)?;
        let records: Vec<serde_json::Value> =
            text.lines().map(serde_json::from_str).collect::<Result<_, _>>()?;
        assert_eq!(records[0]["name"], "session_start");
        assert_eq!(records[1]["modality"], "keyboard");
        assert_eq!(records[1]["key_class"], "text_entry");
        assert!(records.iter().all(|line| line.as_object().is_some_and(|fields| {
            fields
                .values()
                .all(|value| !value.is_object() && !value.is_array())
        })));
        focus_modality_row(&mut compositor)?;
        settings_press(&mut compositor, ButtonName::South);
        assert!(!compositor.settings().modality_log);
        assert_eq!(std::fs::read_to_string(&switch)?, "off");
        let stopped = std::fs::read_to_string(&path)?;
        tap(&mut compositor, KEY_Q);
        assert_eq!(std::fs::read_to_string(&path)?, stopped);
        let mut restarted = Compositor::new(&display.handle())?;
        restarted.use_driver_clock();
        restarted.load_modality_log(tehuti::display_mode_store::Store::new(switch), path.clone());
        assert!(!restarted.settings().modality_log);
        tap(&mut restarted, KEY_Q);
        assert_eq!(std::fs::read_to_string(&path)?, stopped);
        focus_modality_row(&mut restarted)?;
        settings_press(&mut restarted, ButtonName::South);
        assert!(restarted.settings().modality_log);
        tap(&mut restarted, KEY_Q);
        assert!(std::fs::read_to_string(&path)?.len() > stopped.len());
        Ok(())
    }
}

fn say_transcript(
    compositor: &mut tehuti::state::Compositor,
    session: u64,
    phrase: &str,
) -> Result<(), Box<dyn core::error::Error>> {
    use tehuti_core::speech::SpeechInput;
    for input in [SpeechInput::Available, SpeechInput::Press, SpeechInput::Release] {
        compositor.speech_input(input);
    }
    compositor.speech_input(SpeechInput::Transcript {
        session,
        text: tehuti_protocol::Text::new(phrase.into())?,
    });
    Ok(())
}

fn read_modality_records(
    path: &std::path::Path,
) -> Result<Vec<tehuti::modality_log::Record>, Box<dyn core::error::Error>> {
    Ok(std::fs::read_to_string(path)?
        .lines()
        .map(|line| serde_json::from_str::<tehuti::modality_log::Line>(line).map(|parsed| parsed.record))
        .collect::<Result<Vec<_>, _>>()?)
}

fn tap_host_key(compositor: &mut tehuti::state::Compositor, code: u32) {
    for pressed in [true, false] {
        compositor.host_key(
            smithay::input::keyboard::Keycode::new(code.saturating_add(8)),
            pressed,
        );
    }
}

#[test]
fn the_activity_log_records_a_tool_word_as_matched() -> Result<(), Box<dyn core::error::Error>> {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        modality_log::{FileSink, Record, Recorder, SpeechOutcome, Stamp},
        state::Compositor,
    };
    use tehuti_protocol::Event;

    for phrase in ["keyboard", "mouse mode"] {
        let root = tempfile::tempdir()?;
        let path = root.path().join("modality.jsonl");
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.set_modality_log(Recorder::start(
            FileSink::open(path.clone(), FileSink::DEFAULT_CAP_BYTES)?,
            Stamp {
                elapsed: compositor.start_time.elapsed(),
                unix_ms: 1,
            },
        ));
        compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        say_transcript(&mut compositor, 0, phrase)?;
        if phrase == "keyboard" {
            assert!(
                compositor.on_screen_keyboard().is_open(),
                "keyboard tool word opens the on-screen keyboard"
            );
            say_transcript(&mut compositor, 1, "mouse mode")?;
        }
        drop(compositor.end_modality_log());
        let records = read_modality_records(&path)?;
        let expected_outcomes: Vec<SpeechOutcome> = if phrase == "keyboard" {
            vec![SpeechOutcome::Matched, SpeechOutcome::Dictated]
        } else {
            vec![SpeechOutcome::Matched]
        };
        let actual_outcomes: Vec<SpeechOutcome> = records
            .iter()
            .filter_map(|record| match record {
                Record::Speech { outcome, .. } => Some(*outcome),
                Record::SessionStart
                | Record::SessionEnd
                | Record::Input { .. }
                | Record::Fallback { .. }
                | Record::SurfaceOpened { .. } => None,
            })
            .collect();
        assert_eq!(actual_outcomes, expected_outcomes, "{phrase}: {records:?}");
    }
    Ok(())
}

#[test]
fn key_presses_after_a_tool_word_are_not_after_failed_speech() -> Result<(), Box<dyn core::error::Error>> {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        modality_log::{FileSink, KeyClass, Recorder, Stamp, report},
        state::Compositor,
    };
    use tehuti_protocol::Event;

    let root = tempfile::tempdir()?;
    let path = root.path().join("modality.jsonl");
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.set_modality_log(Recorder::start(
        FileSink::open(path.clone(), FileSink::DEFAULT_CAP_BYTES)?,
        Stamp {
            elapsed: compositor.start_time.elapsed(),
            unix_ms: 1,
        },
    ));
    compositor.handle(&Event::Focus {
        app_id: Some("tool-app".into()),
        title: String::new(),
    });
    say_transcript(&mut compositor, 0, "mouse mode")?;
    tap_host_key(&mut compositor, 16);
    compositor.handle(&Event::Focus {
        app_id: Some("unknown-app".into()),
        title: String::new(),
    });
    say_transcript(&mut compositor, 1, "zebra quartz umbrella")?;
    tap_host_key(&mut compositor, 16);
    drop(compositor.end_modality_log());

    let (lines, skipped) = report::parse(&report::read_log(&path)?);
    let built = report::build(&lines, skipped);
    let after_tool = built
        .situations
        .iter()
        .find(|situation| {
            situation.app_id.as_deref() == Some("tool-app") && situation.key_class == KeyClass::TextEntry
        })
        .expect("tool-app situation recorded");
    assert_eq!(after_tool.after_unmatched_speech, 0, "{built:?}");
    let after_unknown = built
        .situations
        .iter()
        .find(|situation| {
            situation.app_id.as_deref() == Some("unknown-app") && situation.key_class == KeyClass::TextEntry
        })
        .expect("unknown-app situation recorded");
    assert_eq!(after_unknown.after_unmatched_speech, 1, "{built:?}");
    Ok(())
}

#[test]
fn the_activity_log_records_built_in_phrases_as_matched() -> Result<(), Box<dyn core::error::Error>> {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        modality_log::{FileSink, Record, Recorder, SpeechOutcome, Stamp},
        state::Compositor,
    };
    use tehuti_protocol::Event;

    for (phrase, expected) in [
        ("stack", SpeechOutcome::Matched),
        ("type hello", SpeechOutcome::Matched),
        ("tab left", SpeechOutcome::Matched),
        ("zebra quartz umbrella", SpeechOutcome::Unmatched),
    ] {
        let root = tempfile::tempdir()?;
        let path = root.path().join("modality.jsonl");
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.set_modality_log(Recorder::start(
            FileSink::open(path.clone(), FileSink::DEFAULT_CAP_BYTES)?,
            Stamp {
                elapsed: compositor.start_time.elapsed(),
                unix_ms: 1,
            },
        ));
        compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        assert!(!compositor.on_screen_keyboard().is_open());
        say_transcript(&mut compositor, 0, phrase)?;
        drop(compositor.end_modality_log());
        let records = read_modality_records(&path)?;
        let actual_outcomes: Vec<SpeechOutcome> = records
            .iter()
            .filter_map(|record| match record {
                Record::Speech { outcome, .. } => Some(*outcome),
                Record::SessionStart
                | Record::SessionEnd
                | Record::Input { .. }
                | Record::Fallback { .. }
                | Record::SurfaceOpened { .. } => None,
            })
            .collect();
        assert_eq!(actual_outcomes, vec![expected], "{phrase}: {records:?}");
    }
    Ok(())
}
