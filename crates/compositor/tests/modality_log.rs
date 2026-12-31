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
        compositor.handle(&Event::Tick {
            elapsed: core::time::Duration::from_millis(300),
        });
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
        if input == SpeechInput::Release {
            compositor.handle(&tehuti_protocol::Event::Tick {
                elapsed: core::time::Duration::from_millis(300),
            });
        }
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
                | Record::GuideChord { .. }
                | Record::LevelChanged { .. }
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
        ("tab left", SpeechOutcome::Unmatched),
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
                | Record::GuideChord { .. }
                | Record::LevelChanged { .. }
                | Record::SurfaceOpened { .. } => None,
            })
            .collect();
        assert_eq!(actual_outcomes, vec![expected], "{phrase}: {records:?}");
    }
    Ok(())
}

struct CapturedRequest {
    path: String,
    body: String,
}

struct TestCollector {
    addr: core::net::SocketAddr,
    stop: std::sync::Arc<core::sync::atomic::AtomicBool>,
    connections: std::sync::Arc<core::sync::atomic::AtomicUsize>,
    requests: std::sync::Arc<std::sync::Mutex<Vec<CapturedRequest>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TestCollector {
    fn accepting() -> std::io::Result<Self> {
        Self::start(false)
    }

    fn stalling() -> std::io::Result<Self> {
        Self::start(true)
    }

    fn start(stall: bool) -> std::io::Result<Self> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let stop = std::sync::Arc::new(core::sync::atomic::AtomicBool::new(false));
        let connections = std::sync::Arc::new(core::sync::atomic::AtomicUsize::new(0));
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let thread_stop = std::sync::Arc::clone(&stop);
        let thread_connections = std::sync::Arc::clone(&connections);
        let thread_requests = std::sync::Arc::clone(&requests);
        let thread = std::thread::spawn(move || {
            let mut stalled = Vec::new();
            while let Ok((stream, _peer)) = listener.accept() {
                if thread_stop.load(core::sync::atomic::Ordering::Acquire) {
                    break;
                }
                let _previous = thread_connections.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
                if stall {
                    stalled.push(stream);
                } else if let Some(request) = handle_collector_connection(stream) {
                    thread_requests.lock().unwrap().push(request);
                }
            }
            drop(stalled);
        });
        Ok(Self {
            addr,
            stop,
            connections,
            requests,
            thread: Some(thread),
        })
    }

    fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn host_port(&self) -> String {
        self.addr.to_string()
    }

    fn connections(&self) -> usize {
        self.connections.load(core::sync::atomic::Ordering::Acquire)
    }

    fn requests(&self) -> Vec<(String, String)> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| (request.path.clone(), request.body.clone()))
            .collect()
    }

    fn log_records(&self) -> Vec<serde_json::Value> {
        self.requests()
            .into_iter()
            .flat_map(|(_, body)| {
                let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
                parsed["resourceLogs"][0]["scopeLogs"][0]["logRecords"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            })
            .collect()
    }
}

impl Drop for TestCollector {
    fn drop(&mut self) {
        self.stop.store(true, core::sync::atomic::Ordering::Release);
        drop(std::net::TcpStream::connect(self.addr));
        if let Some(handle) = self.thread.take() {
            let _joined = handle.join();
        }
    }
}

fn handle_collector_connection(mut stream: std::net::TcpStream) -> Option<CapturedRequest> {
    use std::io::{Read as _, Write as _};
    let _timeout = stream.set_read_timeout(Some(core::time::Duration::from_secs(2)));
    let mut raw = Vec::new();
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        if let Some(pos) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break pos;
        }
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        raw.extend_from_slice(&chunk[..read]);
    };
    let header_text = String::from_utf8_lossy(&raw[..header_end]).into_owned();
    let path = header_text.lines().next()?.split_whitespace().nth(1)?.to_owned();
    let content_length = header_text
        .lines()
        .skip(1)
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let body_start = header_end.saturating_add(4);
    let total_needed = body_start.saturating_add(content_length);
    while raw.len() < total_needed {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&chunk[..read]);
    }
    let body_end = raw.len().min(total_needed);
    let body = String::from_utf8_lossy(&raw[body_start..body_end]).into_owned();
    let _write = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
    let _flush = stream.flush();
    Some(CapturedRequest { path, body })
}

fn otlp_attr_string<'a>(record: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    record["attributes"].as_array()?.iter().find_map(|attr| {
        (attr["key"].as_str() == Some(key))
            .then(|| attr["value"]["stringValue"].as_str())
            .flatten()
    })
}

fn drive_sample_activity(
    compositor: &mut tehuti::state::Compositor,
) -> Result<(), Box<dyn core::error::Error>> {
    use smithay::input::keyboard::Keycode;
    use tehuti_protocol::{ButtonName, ButtonState, Event};

    compositor.handle(&Event::Focus {
        app_id: Some("editor".into()),
        title: String::new(),
    });
    compositor.host_key(Keycode::new(29 + 8), true);
    tap_host_key(compositor, 31);
    compositor.host_key(Keycode::new(29 + 8), false);
    compositor.controller_input(tehuti_core::controller::Input::Event(Event::Button {
        name: ButtonName::South,
        state: ButtonState::Pressed,
    }));
    say_transcript(compositor, 0, "zebra quartz umbrella")?;
    Ok(())
}

#[derive(Clone, Default)]
struct WarningCapture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for WarningCapture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| std::io::Error::other("log lock poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn press_settings_button(compositor: &mut tehuti::state::Compositor, name: tehuti_protocol::ButtonName) {
    for state in [
        tehuti_protocol::ButtonState::Released,
        tehuti_protocol::ButtonState::Pressed,
    ] {
        compositor.handle(&tehuti_protocol::Event::Button { name, state });
    }
}

fn focus_modality_log_row(
    compositor: &mut tehuti::state::Compositor,
) -> Result<(), Box<dyn core::error::Error>> {
    use tehuti_protocol::{ButtonName, Event, Text};
    compositor.handle(&Event::Speech {
        text: Text::new("Pop the hood.".into())?,
    });
    press_settings_button(compositor, ButtonName::DpadDown);
    press_settings_button(compositor, ButtonName::South);
    press_settings_button(compositor, ButtonName::DpadDown);
    press_settings_button(compositor, ButtonName::DpadDown);
    assert_eq!(
        compositor.settings().input.focus.row,
        tehuti_core::dispatch::InputSettings::MODALITY_LOG_ROW,
        "input settings focused on local activity log row"
    );
    Ok(())
}

fn assert_exported_sample_activity(collector: &TestCollector) -> Result<(), Box<dyn core::error::Error>> {
    use tehuti::modality_log::otlp;
    let requests = collector.requests();
    assert!(!requests.is_empty(), "collector received OTLP requests");
    assert!(
        requests.iter().all(|(path, _)| path == "/v1/logs"),
        "all requests target /v1/logs: {requests:?}"
    );
    let first: serde_json::Value = serde_json::from_str(&requests[0].1)?;
    let resource_attrs = first["resourceLogs"][0]["resource"]["attributes"]
        .as_array()
        .expect("resource attributes");
    assert!(
        resource_attrs.iter().any(|attr| {
            attr["key"] == "service.name" && attr["value"]["stringValue"] == otlp::SERVICE_NAME
        }),
        "service.name=tehuti: {resource_attrs:?}"
    );
    assert!(
        resource_attrs.iter().any(|attr| {
            attr["key"] == "service.version" && attr["value"]["stringValue"] == otlp::service_version()
        }),
        "service.version set: {resource_attrs:?}"
    );

    let log_records = collector.log_records();
    assert!(
        log_records.iter().any(|record| {
            record["body"]["stringValue"] == "input"
                && otlp_attr_string(record, "tehuti.modality") == Some("keyboard")
                && otlp_attr_string(record, "tehuti.key_class") == Some("shortcut")
                && otlp_attr_string(record, "tehuti.app_id") == Some("editor")
                && record["timeUnixNano"]
                    .as_str()
                    .is_some_and(|time| !time.is_empty())
        }),
        "keyboard input exported: {log_records:?}"
    );
    assert!(
        log_records.iter().any(|record| {
            record["body"]["stringValue"] == "input"
                && otlp_attr_string(record, "tehuti.modality") == Some("pad")
                && otlp_attr_string(record, "tehuti.app_id") == Some("editor")
                && otlp_attr_string(record, "tehuti.key_class").is_none()
        }),
        "pad input exported without empty key_class: {log_records:?}"
    );
    assert!(
        log_records.iter().any(|record| {
            record["body"]["stringValue"] == "speech"
                && otlp_attr_string(record, "tehuti.outcome") == Some("unmatched")
                && otlp_attr_string(record, "tehuti.app_id") == Some("editor")
        }),
        "speech outcome exported: {log_records:?}"
    );
    Ok(())
}

#[test]
fn activity_records_reach_the_collector_only_when_an_endpoint_is_set()
-> Result<(), Box<dyn core::error::Error>> {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{display_mode_store::Store, state::Compositor};

    let collector = TestCollector::accepting()?;

    let with_root = tempfile::tempdir()?;
    let with_log = with_root.path().join("modality.jsonl");
    std::fs::write(
        with_root.path().join("otlp-endpoint"),
        format!("{}\n", collector.base_url()),
    )?;
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.load_modality_log(
        Store::new(with_root.path().join("modality-log")),
        with_log.clone(),
    );
    drive_sample_activity(&mut compositor)?;
    drop(compositor.end_modality_log());
    assert_exported_sample_activity(&collector)?;

    let connections_with = collector.connections();
    let without_root = tempfile::tempdir()?;
    let without_log = without_root.path().join("modality.jsonl");
    let mut local_only = Compositor::new(&display.handle())?;
    local_only.load_modality_log(
        Store::new(without_root.path().join("modality-log")),
        without_log.clone(),
    );
    drive_sample_activity(&mut local_only)?;
    drop(local_only.end_modality_log());

    assert_eq!(
        collector.connections(),
        connections_with,
        "without endpoint file the collector gets no connection"
    );
    assert_eq!(
        read_modality_records(&without_log)?,
        read_modality_records(&with_log)?,
        "local file holds the same records without an endpoint"
    );
    Ok(())
}

#[test]
fn the_export_never_carries_a_transcript() -> Result<(), Box<dyn core::error::Error>> {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{display_mode_store::Store, state::Compositor};
    use tehuti_protocol::Event;

    let collector = TestCollector::accepting()?;
    let root = tempfile::tempdir()?;
    let switch = root.path().join("modality-log");
    let modality_path = root.path().join("modality.jsonl");
    let speech_path = root.path().join("speech.jsonl");
    std::fs::write(&switch, "on\n")?;
    std::fs::write(
        root.path().join("otlp-endpoint"),
        format!("{}\n", collector.base_url()),
    )?;

    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.load_modality_log(Store::new(switch.clone()), modality_path);
    compositor.load_speech_log(&Store::new(switch), speech_path.clone(), 7);
    compositor.handle(&Event::Focus {
        app_id: Some("editor".into()),
        title: String::new(),
    });
    say_transcript(&mut compositor, 0, "obsidian flamingo telescope")?;
    drop(compositor.end_modality_log());

    let speech_log_text = std::fs::read_to_string(&speech_path)?;
    assert!(
        speech_log_text.contains("obsidian flamingo telescope"),
        "speech take log recorded the transcript: {speech_log_text}"
    );
    let requests = collector.requests();
    assert!(!requests.is_empty(), "activity log exported to collector");
    let records = collector.log_records();
    assert!(
        records
            .iter()
            .any(|record| record["body"]["stringValue"] == "speech"),
        "speech activity record exported: {records:?}"
    );
    for (_, body) in &requests {
        let lower = body.to_ascii_lowercase();
        for word in ["obsidian", "flamingo", "telescope"] {
            assert!(
                !lower.contains(word),
                "transcript word '{word}' leaked in OTLP body: {body}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_collector_that_never_answers_does_not_delay_input() -> Result<(), Box<dyn core::error::Error>> {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        display_mode_store::Store,
        modality_log::{Modality, Record},
        state::Compositor,
    };
    use tehuti_protocol::Event;

    let collector = TestCollector::stalling()?;
    let root = tempfile::tempdir()?;
    let switch = root.path().join("modality-log");
    let path = root.path().join("modality.jsonl");
    std::fs::write(
        root.path().join("otlp-endpoint"),
        format!("{}\n", collector.base_url()),
    )?;

    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.load_modality_log(Store::new(switch), path.clone());
    compositor.handle(&Event::Focus {
        app_id: Some("editor".into()),
        title: String::new(),
    });

    let started = std::time::Instant::now();
    for _press in 0..2_000 {
        tap_host_key(&mut compositor, 16);
    }
    let elapsed = started.elapsed();

    assert!(
        elapsed < core::time::Duration::from_secs(1),
        "2000 key presses took {elapsed:?}, expected under 1s"
    );
    let keyboard_records = read_modality_records(&path)?
        .into_iter()
        .filter(|record| {
            matches!(
                record,
                Record::Input {
                    modality: Modality::Keyboard,
                    ..
                }
            )
        })
        .count();
    assert_eq!(keyboard_records, 2_000, "all 2000 key presses written locally");
    assert!(
        compositor.modality_log_otlp_dropped() > 0,
        "queue overflow drops records when collector never answers"
    );
    let shutdown_started = std::time::Instant::now();
    drop(compositor.end_modality_log());
    assert!(
        shutdown_started.elapsed() < core::time::Duration::from_secs(2),
        "shutdown wait stays bounded"
    );
    Ok(())
}

fn wait_for_collector_records(
    collector: &TestCollector,
    timeout: core::time::Duration,
) -> Result<(), Box<dyn core::error::Error>> {
    let deadline = std::time::Instant::now()
        .checked_add(timeout)
        .ok_or("deadline overflow")?;
    while collector.log_records().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(core::time::Duration::from_millis(10));
    }
    assert!(
        !collector.log_records().is_empty(),
        "export runs before turning the switch off"
    );
    Ok(())
}

#[test]
fn turning_the_activity_log_off_stops_the_export() -> Result<(), Box<dyn core::error::Error>> {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{display_mode_store::Store, state::Compositor};
    use tehuti_protocol::{ButtonName, Event};

    let collector = TestCollector::accepting()?;
    let root = tempfile::tempdir()?;
    let path = root.path().join("modality.jsonl");
    std::fs::write(
        root.path().join("otlp-endpoint"),
        format!("{}\n", collector.base_url()),
    )?;

    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.use_driver_clock();
    compositor.load_modality_log(Store::new(root.path().join("modality-log")), path.clone());
    compositor.handle(&Event::Focus {
        app_id: Some("editor".into()),
        title: String::new(),
    });
    for _press in 0..100 {
        tap_host_key(&mut compositor, 30);
    }
    wait_for_collector_records(&collector, core::time::Duration::from_secs(2))?;

    let received_before = collector.log_records().len();
    let written_before = std::fs::read_to_string(&path)?.lines().count();
    assert!(
        received_before < written_before,
        "a record is still queued when the switch goes off"
    );

    focus_modality_log_row(&mut compositor)?;
    press_settings_button(&mut compositor, ButtonName::South);
    assert!(!compositor.settings().modality_log, "switch turned off");
    let stopped_local = std::fs::read_to_string(&path)?;

    for _press in 0..150 {
        tap_host_key(&mut compositor, 59);
    }
    std::thread::sleep(core::time::Duration::from_millis(100));
    drop(compositor.end_modality_log());

    assert_eq!(
        std::fs::read_to_string(&path)?,
        stopped_local,
        "new key presses do not reach the local file"
    );
    let after_records = collector.log_records();
    assert_eq!(
        after_records.len(),
        received_before,
        "neither queued nor new records reach the collector"
    );
    assert!(
        !after_records
            .iter()
            .any(|record| otlp_attr_string(record, "tehuti.key_class") == Some("function")),
        "no post-off function key press reached the collector"
    );
    Ok(())
}

fn check_unusable_endpoint_case(
    display: &smithay::reexports::wayland_server::Display<tehuti::state::Compositor>,
    contents: &str,
    expect_warning: bool,
) -> Result<(), Box<dyn core::error::Error>> {
    use tehuti::{
        display_mode_store::Store,
        modality_log::{Modality, Record},
        state::Compositor,
    };
    use tehuti_protocol::Event;

    let root = tempfile::tempdir()?;
    let path = root.path().join("modality.jsonl");
    let endpoint_file = root.path().join("otlp-endpoint");
    std::fs::write(&endpoint_file, contents)?;

    let captured = WarningCapture::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || writer.clone())
        .finish();

    let mut compositor = Compositor::new(&display.handle())?;
    tracing::subscriber::with_default(subscriber, || {
        compositor.load_modality_log(Store::new(root.path().join("modality-log")), path.clone());
        compositor.handle(&Event::Focus {
            app_id: Some("editor".into()),
            title: String::new(),
        });
        tap_host_key(&mut compositor, 16);
        drop(compositor.end_modality_log());
    });

    let records = read_modality_records(&path)?;
    assert!(
        records.iter().any(|record| matches!(
            record,
            Record::Input {
                modality: Modality::Keyboard,
                ..
            }
        )),
        "activity log still works for {contents:?}: {records:?}"
    );
    let log_text = String::from_utf8_lossy(
        &captured
            .0
            .lock()
            .map_err(|_| std::io::Error::other("log lock poisoned"))?,
    )
    .into_owned();
    let endpoint_display = endpoint_file.display().to_string();
    let warnings = log_text
        .lines()
        .filter(|line| line.contains("WARN") && line.contains(&endpoint_display))
        .count();
    assert_eq!(
        warnings,
        usize::from(expect_warning),
        "warning count for {contents:?}: {log_text}"
    );
    Ok(())
}

#[test]
fn an_unusable_endpoint_value_sends_nothing() -> Result<(), Box<dyn core::error::Error>> {
    use smithay::reexports::wayland_server::Display;
    use tehuti::state::Compositor;

    let collector = TestCollector::accepting()?;
    let bare_collector = format!("{}\n", collector.host_port());
    let cases = [
        ("", false),
        ("\nhttp://127.0.0.1:4318\n", false),
        ("localhost:4318\n", true),
        (bare_collector.as_str(), true),
    ];

    let display = Display::<Compositor>::new()?;
    for (contents, expect_warning) in cases {
        check_unusable_endpoint_case(&display, contents, expect_warning)?;
    }
    assert_eq!(
        collector.connections(),
        0,
        "unusable endpoint values send nothing"
    );
    Ok(())
}

fn shipped_phrases() -> Vec<String> {
    let mut phrases: Vec<String> = tehuti_core::phrases::command_listing()
        .lines()
        .skip(1)
        .filter_map(|line| line.split('\t').nth(1))
        .flat_map(|cell| cell.split(", "))
        .map(|words| {
            words
                .trim_end_matches(" (Norwegian)")
                .replace("<name>", "notes")
                .to_owned()
        })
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

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn the_log_records_what_the_dispatcher_did() {
    use proptest::{prelude::*, test_runner::TestRunner};
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        modality_log::{FileSink, Record, Recorder, SpeechOutcome, Stamp},
        state::Compositor,
    };
    use tehuti_core::SpeechPreview;
    use tehuti_protocol::{ButtonName, ButtonState, Event, parse_context};

    let phrase = prop_oneof![
        prop::sample::select(shipped_phrases()),
        "[a-z]{1,10}( [a-z]{1,10}){0,3}",
    ];
    let mut runner = TestRunner::new(ProptestConfig::with_cases(48));
    runner
        .run(
            &(phrase, any::<bool>(), any::<bool>(), any::<bool>()),
            |(phrase, mapped, columns, keyboard)| {
                let root = tempfile::tempdir().map_err(|error| TestCaseError::fail(error.to_string()))?;
                let path = root.path().join("modality.jsonl");
                let display =
                    Display::<Compositor>::new().map_err(|error| TestCaseError::fail(error.to_string()))?;
                let mut compositor = Compositor::new(&display.handle())
                    .map_err(|error| TestCaseError::fail(error.to_string()))?;
                if mapped {
                    let escaped = phrase.replace('\\', "\\\\").replace('"', "\\\"");
                    let context = parse_context(&format!(
                        "app_id = 'editor'\n[buttons]\n[speech]\n\"{escaped}\" = {{ key = 'enter' }}"
                    ))
                    .map_err(TestCaseError::fail)?;
                    compositor.set_contexts(vec![context]);
                }
                compositor.handle(&Event::Focus {
                    app_id: Some("editor".into()),
                    title: String::new(),
                });
                if columns {
                    for state in [ButtonState::Pressed, ButtonState::Released] {
                        compositor.handle(&Event::Button {
                            name: ButtonName::Guide,
                            state,
                        });
                    }
                }
                if keyboard {
                    say_transcript(&mut compositor, 0, "keyboard")
                        .map_err(|error| TestCaseError::fail(error.to_string()))?;
                    prop_assert!(compositor.on_screen_keyboard().is_open());
                }
                let expected = match tehuti_core::preview_speech(&compositor, &phrase) {
                    SpeechPreview::Runs(_) | SpeechPreview::Plugin(_) => SpeechOutcome::Matched,
                    SpeechPreview::Types if keyboard => SpeechOutcome::Dictated,
                    SpeechPreview::Types => SpeechOutcome::Matched,
                    SpeechPreview::Nothing => SpeechOutcome::Unmatched,
                };
                compositor.set_modality_log(Recorder::start(
                    FileSink::open(path.clone(), FileSink::DEFAULT_CAP_BYTES)
                        .map_err(|error| TestCaseError::fail(error.to_string()))?,
                    Stamp {
                        elapsed: compositor.start_time.elapsed(),
                        unix_ms: 1,
                    },
                ));
                say_transcript(&mut compositor, 1, &phrase)
                    .map_err(|error| TestCaseError::fail(error.to_string()))?;
                drop(compositor.end_modality_log());
                let records =
                    read_modality_records(&path).map_err(|error| TestCaseError::fail(error.to_string()))?;
                let logged: Vec<SpeechOutcome> = records
                    .iter()
                    .filter_map(|record| {
                        if let Record::Speech { outcome, .. } = record {
                            Some(*outcome)
                        } else {
                            None
                        }
                    })
                    .collect();
                prop_assert_eq!(
                    logged,
                    vec![expected],
                    "{:?} mapped={} columns={} keyboard={}",
                    phrase,
                    mapped,
                    columns,
                    keyboard
                );
                Ok(())
            },
        )
        .unwrap();
}
