use super::report::{build, parse, render};
use super::*;
use proptest::prelude::*;

const KEY_A: u32 = 30;
const KEY_S: u32 = 31;

fn stamp(millis: u64) -> Stamp {
    Stamp {
        elapsed: Duration::from_millis(millis),
        unix_ms: millis,
    }
}

fn records(lines: &[String]) -> Vec<Record> {
    lines
        .iter()
        .map(|line| serde_json::from_str::<Line>(line).map(|parsed| parsed.record))
        .collect::<Result<_, _>>()
        .unwrap()
}

#[derive(Clone, Debug)]
enum Notice {
    Key { code: u32, pressed: bool },
    Speech(SpeechOutcome),
    Press(Modality),
    Wait(u64),
}

fn notice() -> impl Strategy<Value = Notice> {
    let outcome = prop_oneof![
        Just(SpeechOutcome::Matched),
        Just(SpeechOutcome::Unmatched),
        Just(SpeechOutcome::Dictated)
    ];
    let modality = prop_oneof![Just(Modality::Pad), Just(Modality::Pointer), Just(Modality::Osk)];
    prop_oneof![
        4 => (prop_oneof![1_u32..130, Just(29_u32), Just(125_u32)], any::<bool>())
            .prop_map(|(code, pressed)| Notice::Key { code, pressed }),
        2 => outcome.prop_map(Notice::Speech),
        1 => modality.prop_map(Notice::Press),
        2 => (0_u64..15_000).prop_map(Notice::Wait),
    ]
}

fn run(notices: &[Notice], app_id: Option<&str>) -> Vec<String> {
    let mut now = 0_u64;
    let mut recorder = Recorder::start(Vec::new(), stamp(now));
    for notice in notices {
        match notice {
            Notice::Key { code, pressed } => recorder.key(*code, *pressed, app_id, stamp(now)),
            Notice::Speech(outcome) => recorder.speech(*outcome, app_id, stamp(now)),
            Notice::Press(modality) => recorder.press(*modality, app_id, stamp(now)),
            Notice::Wait(millis) => now = now.saturating_add(*millis),
        }
    }
    recorder.end(stamp(now))
}

#[test]
fn a_modifier_alone_is_no_action_and_a_key_under_it_is_a_shortcut() {
    let lines = run(
        &[
            Notice::Key {
                code: 29,
                pressed: true,
            },
            Notice::Key {
                code: KEY_S,
                pressed: true,
            },
            Notice::Key {
                code: KEY_S,
                pressed: false,
            },
            Notice::Key {
                code: 29,
                pressed: false,
            },
            Notice::Key {
                code: KEY_A,
                pressed: true,
            },
        ],
        Some("editor"),
    );
    let classes: Vec<_> = records(&lines)
        .into_iter()
        .filter_map(|record| match record {
            Record::Input { key_class, .. } => key_class,
            Record::SessionStart
            | Record::SessionEnd
            | Record::Speech { .. }
            | Record::Fallback { .. }
            | Record::GuideChord { .. }
            | Record::LevelChanged { .. }
            | Record::SurfaceOpened { .. } => None,
        })
        .collect();
    assert_eq!(classes, [KeyClass::Shortcut, KeyClass::TextEntry], "{lines:?}");
}

#[test]
fn a_key_soon_after_an_unmatched_transcript_is_a_fallback() {
    let lines = run(
        &[
            Notice::Speech(SpeechOutcome::Unmatched),
            Notice::Wait(3_000),
            Notice::Key {
                code: KEY_A,
                pressed: true,
            },
        ],
        Some("editor"),
    );
    assert!(
        records(&lines).contains(&Record::Fallback {
            app_id: Some("editor".into()),
            key_class: KeyClass::TextEntry,
            after_ms: 3_000,
        }),
        "{lines:?}"
    );
}

#[test]
fn a_session_is_a_span_from_start_to_end() {
    let lines = records(&run(&[Notice::Wait(5)], None));
    assert_eq!(lines, [Record::SessionStart, Record::SessionEnd], "span");
}

proptest! {
    #[test]
    fn a_modifier_or_shift_alone_never_classifies(held in any::<bool>()) {
        for code in [29_u32, 97, 56, 100, 125, 126, 42, 54, 58] {
            prop_assert_eq!(classify(code, held), None, "code {}", code);
        }
    }

    #[test]
    fn every_other_key_under_a_command_modifier_is_a_shortcut(code in 0_u32..256) {
        prop_assume!(classify(code, false).is_some());
        prop_assert_eq!(classify(code, true), Some(KeyClass::Shortcut), "code {}", code);
    }

    #[test]
    fn fallbacks_follow_an_unmatched_transcript_within_the_window_once(
        notices in proptest::collection::vec(notice(), 0..60)
    ) {
        let mut now = 0_u64;
        let mut unmatched_at: Option<u64> = None;
        let mut recorder = Recorder::start(Vec::new(), stamp(0));
        for notice in &notices {
            let before = recorder.sink.len();
            match notice {
                Notice::Key { code, pressed } => recorder.key(*code, *pressed, None, stamp(now)),
                Notice::Speech(outcome) => {
                    recorder.speech(*outcome, None, stamp(now));
                    unmatched_at = (*outcome == SpeechOutcome::Unmatched).then_some(now);
                }
                Notice::Press(modality) => recorder.press(*modality, None, stamp(now)),
                Notice::Wait(millis) => now = now.saturating_add(*millis),
            }
            let written = records(recorder.sink.get(before..).unwrap_or_default());
            let keyboard = written.iter().any(|record| matches!(
                record,
                Record::Input { modality: Modality::Keyboard, .. }
            ));
            let fallbacks: Vec<u64> = written.iter().filter_map(|record| match record {
                Record::Fallback { after_ms, .. } => Some(*after_ms),
                Record::SessionStart
                | Record::SessionEnd
                | Record::Input { .. }
                | Record::Speech { .. }
                | Record::GuideChord { .. }
                | Record::LevelChanged { .. }
                | Record::SurfaceOpened { .. } => None,
            }).collect();
            if keyboard {
                let expected = unmatched_at
                    .take()
                    .map(|when| now.saturating_sub(when))
                    .filter(|after| *after <= 10_000);
                prop_assert_eq!(fallbacks.first().copied(), expected, "{:?}", notices);
            }
            prop_assert!(fallbacks.len() <= 1, "{:?}", fallbacks);
        }
    }

    #[test]
    fn the_report_counts_every_keyboard_press_once_and_bursts_never_exceed_presses(
        notices in proptest::collection::vec(notice(), 0..80),
        app in prop_oneof![Just(None), Just(Some("editor")), Just(Some("viewer"))],
    ) {
        let lines = run(&notices, app);
        let presses = records(&lines).iter().filter(|record| matches!(
            record,
            Record::Input { modality: Modality::Keyboard, .. }
        )).count();
        let (parsed, skipped) = parse(&lines.join("\n"));
        let report = build(&parsed, skipped);
        let counted: u64 = report.situations.iter().map(|situation| situation.presses).sum();
        prop_assert_eq!(counted, u64::try_from(presses).unwrap(), "presses");
        prop_assert_eq!(skipped, 0, "skipped");
        for situation in &report.situations {
            prop_assert!(situation.occurrences >= 1 && situation.occurrences <= situation.presses, "{:?}", situation);
        }
        for pair in report.situations.windows(2) {
            prop_assert!(pair[0].occurrences >= pair[1].occurrences, "ranked {:?}", report.situations);
        }
    }

    #[test]
    fn a_line_reads_back_as_the_record_it_was_written_from(
        notices in proptest::collection::vec(notice(), 0..30)
    ) {
        let lines = run(&notices, Some("editor"));
        let (parsed, skipped) = parse(&lines.join("\n"));
        prop_assert_eq!(skipped, 0, "skipped");
        prop_assert_eq!(parsed.len(), lines.len(), "count");
    }
}

#[test]
fn presses_far_apart_are_separate_occurrences_and_close_ones_one() {
    let lines = run(
        &[
            Notice::Key {
                code: KEY_A,
                pressed: true,
            },
            Notice::Wait(500),
            Notice::Key {
                code: KEY_S,
                pressed: true,
            },
            Notice::Wait(60_000),
            Notice::Key {
                code: KEY_A,
                pressed: true,
            },
        ],
        Some("editor"),
    );
    let (parsed, skipped) = parse(&lines.join("\n"));
    let report = build(&parsed, skipped);
    let situation = report.situations.first().unwrap();
    assert_eq!((situation.occurrences, situation.presses), (2, 3), "{report:?}");
}

#[test]
fn a_cut_off_line_is_skipped_not_fatal() {
    let (parsed, skipped) =
        parse("{\"time_unix_ms\":1,\"name\":\"session_start\"}\n{\"time_unix_ms\":2,\"na");
    assert_eq!((parsed.len(), skipped), (1, 1), "parsed");
}

#[test]
fn the_rendered_report_ranks_the_most_used_situation_first() {
    let mut notices = Vec::new();
    for _burst in 0..3 {
        notices.push(Notice::Key {
            code: 103,
            pressed: true,
        });
        notices.push(Notice::Wait(5_000));
    }
    notices.push(Notice::Key {
        code: KEY_A,
        pressed: true,
    });
    let lines = run(&notices, Some("viewer"));
    let (parsed, skipped) = parse(&lines.join("\n"));
    let text = render(&build(&parsed, skipped), 10);
    let navigation = text.find("navigation").unwrap();
    let typing = text.find("text entry").unwrap();
    assert!(navigation < typing, "{text}");
    assert!(text.contains("Inputs: keyboard 4"), "{text}");
}

#[test]
fn the_file_moves_aside_at_the_cap_so_both_files_stay_under_it() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("state/modality.jsonl");
    let mut sink = FileSink::open(path.clone(), 200).unwrap();
    for _line in 0..100 {
        sink.append("{\"time_unix_ms\":0,\"name\":\"session_start\"}")
            .unwrap();
    }
    for file in [path.clone(), FileSink::rotated(&path)] {
        let size = std::fs::metadata(&file).unwrap().len();
        assert!(size > 0 && size <= 200, "{} is {size} bytes", file.display());
    }
    let (parsed, skipped) = parse(&report::read_log(&path).unwrap());
    assert!(!parsed.is_empty() && skipped == 0, "read back");
}

#[test]
fn the_switch_file_turns_the_log_off_and_absence_leaves_it_on() {
    let root = tempfile::tempdir().unwrap();
    let switch = crate::display_mode_store::Store::new(root.path().join("modality-log"));
    assert!(enabled(&switch), "absent");
    std::fs::write(root.path().join("modality-log"), "off\n").unwrap();
    assert!(!enabled(&switch), "off");
    std::fs::write(root.path().join("modality-log"), "on\n").unwrap();
    assert!(enabled(&switch), "on");
}

const HOUR_MS: u64 = 3_600_000;
const DECEMBER_1_2026_UTC_MS: u64 = 1_796_083_200_000;

fn keyboard_press(time: u64, app: &str) -> String {
    format!(
        "{{\"time_unix_ms\":{time},\"name\":\"input\",\"modality\":\"keyboard\",\"app_id\":\"{app}\",\"key_class\":\"navigation\"}}"
    )
}

fn session_line(time: u64, name: &str) -> String {
    format!("{{\"time_unix_ms\":{time},\"name\":\"{name}\"}}")
}

#[test]
fn session_time_runs_to_the_end_or_to_the_last_record_of_a_session_without_end() {
    let lines = [
        session_line(DECEMBER_1_2026_UTC_MS, "session_start"),
        session_line(DECEMBER_1_2026_UTC_MS + HOUR_MS, "session_end"),
        session_line(DECEMBER_1_2026_UTC_MS + 5 * HOUR_MS, "session_start"),
        keyboard_press(DECEMBER_1_2026_UTC_MS + 6 * HOUR_MS, "editor"),
        session_line(DECEMBER_1_2026_UTC_MS + 10 * HOUR_MS, "session_start"),
        keyboard_press(DECEMBER_1_2026_UTC_MS + 12 * HOUR_MS, "editor"),
    ];
    let (parsed, skipped) = parse(&lines.join("\n"));
    let report = build(&parsed, skipped);
    assert_eq!(
        report.session_ms,
        4 * HOUR_MS,
        "1 h ended + 1 h cut off + 2 h open"
    );
    let span = report.covered.unwrap();
    assert_eq!(
        (span.first_unix_ms, span.last_unix_ms),
        (DECEMBER_1_2026_UTC_MS, DECEMBER_1_2026_UTC_MS + 12 * HOUR_MS)
    );
}

#[test]
fn the_rendered_report_states_its_dates_and_hours_and_rates_each_situation_per_hour() {
    let lines = [
        session_line(DECEMBER_1_2026_UTC_MS, "session_start"),
        keyboard_press(DECEMBER_1_2026_UTC_MS + 60_000, "editor"),
        keyboard_press(DECEMBER_1_2026_UTC_MS + 600_000, "editor"),
        keyboard_press(DECEMBER_1_2026_UTC_MS + 1_200_000, "editor"),
        session_line(DECEMBER_1_2026_UTC_MS + 2 * HOUR_MS, "session_end"),
    ];
    let (parsed, skipped) = parse(&lines.join("\n"));
    let text = render(&build(&parsed, skipped), 10);
    assert!(
        text.contains("Covers: 2026-12-01 to 2026-12-01 (UTC), 2.0 h in sessions"),
        "{text}"
    );
    let row = text.lines().find(|line| line.contains("editor")).unwrap();
    assert!(row.contains(" 1.5 "), "3 times in 2 h: {row}");
}

#[test]
fn a_report_without_session_time_shows_no_rate() {
    let (parsed, skipped) = parse(&keyboard_press(DECEMBER_1_2026_UTC_MS, "editor"));
    let text = render(&build(&parsed, skipped), 10);
    let row = text.lines().find(|line| line.contains("editor")).unwrap();
    assert!(row.contains(" - "), "{row}");
}

#[test]
fn the_rate_per_hour_rounds_to_the_nearest_tenth() {
    let lines = [
        session_line(DECEMBER_1_2026_UTC_MS, "session_start"),
        keyboard_press(DECEMBER_1_2026_UTC_MS + 60_000, "editor"),
        keyboard_press(DECEMBER_1_2026_UTC_MS + 600_000, "editor"),
        session_line(DECEMBER_1_2026_UTC_MS + 3 * HOUR_MS, "session_end"),
    ];
    let (parsed, skipped) = parse(&lines.join("\n"));
    let text = render(&build(&parsed, skipped), 10);
    let row = text.lines().find(|line| line.contains("editor")).unwrap();
    assert!(row.contains(" 0.7 "), "2 times in 3 h is 0.67: {row}");
}

proptest! {
    #[test]
    fn session_time_never_exceeds_the_span_the_log_covers(
        steps in proptest::collection::vec((0_u8..3, 0_u64..HOUR_MS), 1..40)
    ) {
        let mut time = DECEMBER_1_2026_UTC_MS;
        let lines: Vec<String> = steps
            .iter()
            .map(|(kind, gap)| {
                time = time.saturating_add(*gap);
                match kind {
                    0 => session_line(time, "session_start"),
                    1 => session_line(time, "session_end"),
                    _ => keyboard_press(time, "editor"),
                }
            })
            .collect();
        let (parsed, skipped) = parse(&lines.join("\n"));
        let report = build(&parsed, skipped);
        let span = report.covered.unwrap();
        prop_assert!(report.session_ms <= span.last_unix_ms.saturating_sub(span.first_unix_ms), "{report:?}");
    }
}

#[derive(Clone, Default)]
struct CapturedLogs(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for CapturedLogs {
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

impl CapturedLogs {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

struct ScriptedTransport {
    outcomes: std::sync::Mutex<std::collections::VecDeque<std::io::Result<()>>>,
    bodies: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl otlp::Transport for ScriptedTransport {
    fn post(
        &self,
        _endpoint: &otlp::Endpoint,
        body: &str,
        _timeout: Duration,
        _cancel: &core::sync::atomic::AtomicBool,
    ) -> std::io::Result<()> {
        self.bodies
            .lock()
            .map_err(|_| std::io::Error::other("bodies lock poisoned"))?
            .push(body.to_owned());
        self.outcomes
            .lock()
            .map_err(|_| std::io::Error::other("outcomes lock poisoned"))?
            .pop_front()
            .unwrap_or(Ok(()))
    }
}

fn pad_record() -> impl Strategy<Value = Record> {
    let level = prop_oneof![Just(PadLevel::App), Just(PadLevel::Columns)];
    let outcome = prop_oneof![Just(GuideOutcome::Ran), Just(GuideOutcome::NoAction)];
    prop_oneof![
        level.clone().prop_map(|level| Record::LevelChanged { level }),
        (any::<tehuti_protocol::ButtonName>(), level, outcome).prop_map(|(button, level, outcome)| {
            Record::GuideChord {
                modifier: tehuti_protocol::ButtonName::Guide,
                button,
                level,
                outcome,
            }
        }),
    ]
}

fn any_record() -> impl Strategy<Value = Record> {
    let modality = prop_oneof![
        Just(Modality::Keyboard),
        Just(Modality::Pad),
        Just(Modality::Voice),
        Just(Modality::Pointer),
        Just(Modality::Osk),
    ];
    let key_class = prop_oneof![
        Just(KeyClass::TextEntry),
        Just(KeyClass::Shortcut),
        Just(KeyClass::Navigation),
        Just(KeyClass::Editing),
        Just(KeyClass::Function),
    ];
    let surface = prop_oneof![
        Just(Surface::Launcher),
        Just(Surface::SystemMenu),
        Just(Surface::Keyboard),
        Just(Surface::ChoiceList),
    ];
    let outcome = prop_oneof![
        Just(SpeechOutcome::Matched),
        Just(SpeechOutcome::Unmatched),
        Just(SpeechOutcome::Dictated),
    ];
    let app_id = prop_oneof![
        Just(None),
        Just(Some("editor".to_owned())),
        Just(Some("foot".to_owned()))
    ];
    prop_oneof![
        Just(Record::SessionStart),
        Just(Record::SessionEnd),
        pad_record(),
        (
            modality.clone(),
            app_id.clone(),
            proptest::option::of(key_class.clone())
        )
            .prop_map(|(modality, app_id, key_class)| Record::Input {
                modality,
                app_id,
                key_class,
            }),
        (outcome, app_id.clone()).prop_map(|(outcome, app_id)| Record::Speech { outcome, app_id }),
        (app_id.clone(), key_class, 0_u64..60_000).prop_map(|(app_id, key_class, after_ms)| {
            Record::Fallback {
                app_id,
                key_class,
                after_ms,
            }
        }),
        (surface, modality, app_id).prop_map(|(surface, modality, app_id)| {
            Record::SurfaceOpened {
                surface,
                modality,
                app_id,
            }
        }),
    ]
}

#[test]
fn endpoint_parsing_accepts_http_and_https_and_rejects_unusable_values() {
    assert_eq!(otlp::Endpoint::parse(""), Ok(None), "empty");
    assert_eq!(otlp::Endpoint::parse("   \t "), Ok(None), "whitespace");
    assert_eq!(
        otlp::Endpoint::parse("http://localhost:4318")
            .unwrap()
            .unwrap()
            .logs_url(),
        "http://localhost:4318/v1/logs"
    );
    assert_eq!(
        otlp::Endpoint::parse("http://localhost:4318/")
            .unwrap()
            .unwrap()
            .logs_url(),
        "http://localhost:4318/v1/logs"
    );
    assert_eq!(
        otlp::Endpoint::parse("https://otel.example.com:4318/otlp/")
            .unwrap()
            .unwrap()
            .logs_url(),
        "https://otel.example.com:4318/otlp/v1/logs"
    );
    assert_eq!(
        otlp::Endpoint::parse("http://[::1]:4318")
            .unwrap()
            .unwrap()
            .logs_url(),
        "http://[::1]:4318/v1/logs"
    );
    assert_eq!(
        otlp::Endpoint::parse("localhost:4318"),
        Err(otlp::EndpointError::MissingScheme)
    );
    assert_eq!(
        otlp::Endpoint::parse("ftp://localhost:4318"),
        Err(otlp::EndpointError::MissingScheme)
    );
    for invalid in [
        "http://",
        "https:///",
        "http://localhost:4318 extra",
        "http://localhost:4318?query=1",
        "http://localhost:4318#frag",
        "http://localhost:4318\"quote",
        "http://:4318",
        "http://localhost:99999",
        "http://localhost:0",
        "http://localhost:+80",
        "http://127.0.0.1:{4318,4319}",
        "http://user:secret@collector.example",
        "http://[::1",
    ] {
        assert_eq!(
            otlp::Endpoint::parse(invalid),
            Err(otlp::EndpointError::InvalidUrl),
            "{invalid}"
        );
    }
}

proptest! {
    #[test]
    fn every_encoded_otlp_record_matches_the_jsonl_record_fields(
        time_unix_ms in 0_u64..2_000_000_000_000_u64,
        record in any_record(),
    ) {
        let line = Line {
            time_unix_ms,
            record: record.clone(),
        };
        let payload = otlp::encode_batch(&[line]);
        let resource_attrs = payload["resourceLogs"][0]["resource"]["attributes"]
            .as_array()
            .unwrap();
        let has_service_name = resource_attrs.iter().any(|attr| {
            attr["key"] == "service.name" && attr["value"]["stringValue"] == otlp::SERVICE_NAME
        });
        let has_service_version = resource_attrs.iter().any(|attr| {
            attr["key"] == "service.version" && attr["value"]["stringValue"] == otlp::service_version()
        });
        prop_assert!(has_service_name, "service.name missing");
        prop_assert!(has_service_version, "service.version missing");

        let log_record = &payload["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0];
        let expected_time = time_unix_ms.saturating_mul(1_000_000).to_string();
        prop_assert_eq!(
            log_record["timeUnixNano"].as_str(),
            Some(expected_time.as_str())
        );

        let serialized = serde_json::to_value(&record).unwrap();
        let object = serialized.as_object().unwrap();
        prop_assert_eq!(
            log_record["body"]["stringValue"].as_str(),
            object.get("name").and_then(serde_json::Value::as_str)
        );
        let expected: std::collections::BTreeMap<String, String> = object
            .iter()
            .filter(|(key, value)| key.as_str() != "name" && !value.is_null())
            .map(|(key, value)| {
                let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
                (format!("tehuti.{key}"), text)
            })
            .collect();
        let sent: std::collections::BTreeMap<String, String> = log_record["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|attr| {
                let value = &attr["value"];
                let text = value["stringValue"].as_str().or_else(|| value["intValue"].as_str());
                (attr["key"].as_str().unwrap().to_owned(), text.unwrap().to_owned())
            })
            .collect();
        prop_assert_eq!(sent, expected);
    }
}

#[test]
fn exporter_batches_at_size_or_interval_and_flushes_on_shutdown() {
    let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let transport = ScriptedTransport {
        outcomes: std::sync::Mutex::new(std::collections::VecDeque::new()),
        bodies: std::sync::Arc::clone(&bodies),
    };
    let endpoint = otlp::Endpoint::parse("http://localhost:4318").unwrap().unwrap();
    let config = otlp::Config {
        batch_size: 4,
        flush_interval: Duration::from_millis(80),
        request_timeout: Duration::from_secs(1),
        queue_capacity: 20,
        shutdown_wait: Duration::from_secs(1),
    };
    let exporter = otlp::Exporter::spawn(endpoint, transport, config).unwrap();
    for index in 0..4_u64 {
        exporter.enqueue(Line {
            time_unix_ms: index,
            record: Record::SessionStart,
        });
    }
    for _ in 0..50 {
        if !bodies.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(bodies.lock().unwrap().len(), 1, "size batch sent immediately");

    for index in 10..12_u64 {
        exporter.enqueue(Line {
            time_unix_ms: index,
            record: Record::SessionStart,
        });
    }
    for _ in 0..50 {
        if bodies.lock().unwrap().len() >= 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(bodies.lock().unwrap().len(), 2, "interval batch sent");

    exporter.enqueue(Line {
        time_unix_ms: 99,
        record: Record::SessionEnd,
    });
    exporter.flush_and_stop();
    assert_eq!(bodies.lock().unwrap().len(), 3, "shutdown flushed remainder");
}

#[test]
fn exporter_drops_failed_batches_warns_once_and_logs_dropped_count_on_recovery() {
    let logs = CapturedLogs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut outcomes = std::collections::VecDeque::new();
    outcomes.push_back(Err(std::io::Error::other("collector down")));
    outcomes.push_back(Err(std::io::Error::other("still down")));
    outcomes.push_back(Ok(()));
    outcomes.push_back(Ok(()));
    let transport = ScriptedTransport {
        outcomes: std::sync::Mutex::new(outcomes),
        bodies: std::sync::Arc::clone(&bodies),
    };
    let endpoint = otlp::Endpoint::parse("http://localhost:4318").unwrap().unwrap();
    let config = otlp::Config {
        batch_size: 2,
        flush_interval: Duration::from_secs(5),
        request_timeout: Duration::from_secs(1),
        queue_capacity: 20,
        shutdown_wait: Duration::from_secs(1),
    };
    let exporter = otlp::Exporter::spawn(endpoint, transport, config).unwrap();
    for index in 0..8_u64 {
        exporter.enqueue(Line {
            time_unix_ms: index,
            record: Record::SessionStart,
        });
    }
    exporter.flush_and_stop();
    assert_eq!(bodies.lock().unwrap().len(), 4, "no retries of failed batches");
    assert_eq!(exporter.dropped(), 4, "two batches of two dropped");
    let captured = logs.text();
    let warnings = captured
        .lines()
        .filter(|line| line.contains("WARN") && line.contains("otlp activity log export failed"))
        .count();
    let recoveries = captured
        .lines()
        .filter(|line| line.contains("INFO") && line.contains("otlp activity log export resumed"))
        .collect::<Vec<_>>();
    assert_eq!(warnings, 1, "one warning on first failure: {captured}");
    assert_eq!(recoveries.len(), 1, "one recovery line: {captured}");
    assert!(
        recoveries[0].contains("dropped=4"),
        "recovery reports dropped count: {captured}"
    );
}

#[test]
fn missing_curl_warns_once_naming_the_package() {
    let logs = CapturedLogs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || writer.clone())
        .finish();
    let available = tracing::subscriber::with_default(subscriber, || {
        otlp::CurlTransport::program_at(PathBuf::from("/nonexistent/tehuti-missing-curl")).available()
    });
    assert!(!available, "missing binary is unavailable");
    let captured = logs.text();
    let warnings = captured
        .lines()
        .filter(|line| line.contains("WARN") && line.contains("curl"))
        .count();
    assert_eq!(warnings, 1, "one warning naming curl: {captured}");
}

#[test]
fn older_lines_in_the_local_file_are_not_sent() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("modality.jsonl");
    std::fs::write(
        &path,
        "{\"time_unix_ms\":1,\"name\":\"input\",\"modality\":\"keyboard\",\"app_id\":\"older-app\",\"key_class\":\"text_entry\"}\n",
    )
    .unwrap();
    let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let transport = ScriptedTransport {
        outcomes: std::sync::Mutex::new(std::collections::VecDeque::new()),
        bodies: std::sync::Arc::clone(&bodies),
    };
    let endpoint = otlp::Endpoint::parse("http://localhost:4318").unwrap().unwrap();
    let exporter = otlp::Exporter::spawn(endpoint, transport, otlp::Config::default()).unwrap();
    let sink = FileSink::open(path, FileSink::DEFAULT_CAP_BYTES).unwrap();
    let recorder = Recorder::start_with_exporter(sink, stamp(10), Some(exporter));
    drop(recorder.end(stamp(20)));
    let joined = bodies.lock().unwrap().join("\n");
    assert!(
        !joined.contains("older-app"),
        "older lines from file must not be sent: {joined}"
    );
    assert!(
        joined.contains("session_start") && joined.contains("session_end"),
        "new lines are sent: {joined}"
    );
}

fn spawn_single_status_server(
    status_line: &'static str,
) -> (core::net::SocketAddr, std::thread::JoinHandle<()>) {
    use std::io::{Read as _, Write as _};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _peer)) = listener.accept() {
            let _timeout = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buffer = [0_u8; 4096];
            let _read = stream.read(&mut buffer);
            let response = format!(
                "HTTP/1.1 {status_line}\r\nLocation: https://collector.example/v1/logs\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _write = stream.write_all(response.as_bytes());
            let _flush = stream.flush();
        }
    });
    (addr, handle)
}

#[test]
fn curl_transport_rejects_redirect_replies_so_batches_are_counted_and_warned() {
    let logs = CapturedLogs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let (addr, server) = spawn_single_status_server("301 Moved Permanently");
    let endpoint = otlp::Endpoint::parse(&format!("http://{addr}")).unwrap().unwrap();
    let config = otlp::Config {
        batch_size: 2,
        flush_interval: Duration::from_secs(5),
        request_timeout: Duration::from_secs(2),
        queue_capacity: 20,
        shutdown_wait: Duration::from_secs(1),
    };
    let exporter = otlp::Exporter::spawn(endpoint, otlp::CurlTransport::default(), config).unwrap();
    for index in 0..2_u64 {
        exporter.enqueue(Line {
            time_unix_ms: index,
            record: Record::SessionStart,
        });
    }
    exporter.flush_and_stop();
    server.join().unwrap();

    assert_eq!(exporter.dropped(), 2, "redirected batch is dropped and counted");
    let captured = logs.text();
    let warnings = captured
        .lines()
        .filter(|line| line.contains("WARN") && line.contains("otlp activity log export failed"))
        .count();
    assert_eq!(warnings, 1, "redirect triggers one failure warning: {captured}");

    let (addr_308, server_308) = spawn_single_status_server("308 Permanent Redirect");
    let endpoint_308 = otlp::Endpoint::parse(&format!("http://{addr_308}"))
        .unwrap()
        .unwrap();
    let cancel = core::sync::atomic::AtomicBool::new(false);
    let result = otlp::Transport::post(
        &otlp::CurlTransport::default(),
        &endpoint_308,
        "{}",
        Duration::from_secs(2),
        &cancel,
    );
    server_308.join().unwrap();
    assert!(result.is_err(), "308 redirect must fail post: {result:?}");
}

struct BlockingTransport {
    started: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
}

impl otlp::Transport for BlockingTransport {
    fn post(
        &self,
        _endpoint: &otlp::Endpoint,
        _body: &str,
        _timeout: Duration,
        cancel: &core::sync::atomic::AtomicBool,
    ) -> std::io::Result<()> {
        let sender = self
            .started
            .lock()
            .map_err(|_| std::io::Error::other("started lock poisoned"))?
            .take();
        if let Some(sender) = sender {
            let _sent = sender.send(());
        }
        while !cancel.load(core::sync::atomic::Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(2));
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "otlp export cancelled",
        ))
    }
}

#[test]
fn shutdown_timeout_counts_and_warns_for_in_flight_and_pending_records() {
    let logs = CapturedLogs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let transport = BlockingTransport {
        started: std::sync::Mutex::new(Some(started_tx)),
    };
    let endpoint = otlp::Endpoint::parse("http://localhost:4318").unwrap().unwrap();
    let config = otlp::Config {
        batch_size: 2,
        flush_interval: Duration::from_secs(5),
        request_timeout: Duration::from_secs(5),
        queue_capacity: 20,
        shutdown_wait: Duration::from_millis(60),
    };
    let exporter = otlp::Exporter::spawn(endpoint, transport, config).unwrap();
    for index in 0..5_u64 {
        exporter.enqueue(Line {
            time_unix_ms: index,
            record: Record::SessionStart,
        });
    }
    started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    exporter.flush_and_stop();

    assert_eq!(
        exporter.dropped(),
        5,
        "in-flight batch and pending queue both counted on shutdown timeout"
    );
    let captured = logs.text();
    let warnings = captured
        .lines()
        .filter(|line| line.contains("WARN") && line.contains("otlp activity log export failed"))
        .count();
    assert_eq!(warnings, 1, "shutdown timeout logs one warning: {captured}");
}

#[test]
fn stopping_immediately_for_switch_off_does_not_count_or_warn() {
    let logs = CapturedLogs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let transport = BlockingTransport {
        started: std::sync::Mutex::new(Some(started_tx)),
    };
    let endpoint = otlp::Endpoint::parse("http://localhost:4318").unwrap().unwrap();
    let config = otlp::Config {
        batch_size: 2,
        flush_interval: Duration::from_secs(5),
        request_timeout: Duration::from_secs(5),
        queue_capacity: 20,
        shutdown_wait: Duration::from_secs(1),
    };
    let exporter = otlp::Exporter::spawn(endpoint, transport, config).unwrap();
    for index in 0..5_u64 {
        exporter.enqueue(Line {
            time_unix_ms: index,
            record: Record::SessionStart,
        });
    }
    started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    exporter.stop_immediately();
    std::thread::sleep(Duration::from_millis(30));

    assert_eq!(exporter.dropped(), 0, "switch-off does not count dropped records");
    let captured = logs.text();
    assert!(!captured.contains("WARN"), "switch-off does not warn: {captured}");
}

struct GatedFirstBatchTransport {
    first_started: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
    first_release: std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    post_times: std::sync::Arc<std::sync::Mutex<Vec<std::time::Instant>>>,
}

impl otlp::Transport for GatedFirstBatchTransport {
    fn post(
        &self,
        _endpoint: &otlp::Endpoint,
        _body: &str,
        _timeout: Duration,
        _cancel: &core::sync::atomic::AtomicBool,
    ) -> std::io::Result<()> {
        let now = std::time::Instant::now();
        self.post_times
            .lock()
            .map_err(|_| std::io::Error::other("post_times lock poisoned"))?
            .push(now);
        let sender = self
            .first_started
            .lock()
            .map_err(|_| std::io::Error::other("first_started lock poisoned"))?
            .take();
        if let Some(sender) = sender {
            let _sent = sender.send(());
        }
        let receiver = self
            .first_release
            .lock()
            .map_err(|_| std::io::Error::other("first_release lock poisoned"))?
            .take();
        if let Some(receiver) = receiver {
            let _released = receiver.recv_timeout(Duration::from_secs(2));
        }
        Ok(())
    }
}

#[test]
fn records_left_behind_a_batch_keep_their_original_queue_clock() {
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let post_times = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let transport = GatedFirstBatchTransport {
        first_started: std::sync::Mutex::new(Some(started_tx)),
        first_release: std::sync::Mutex::new(Some(release_rx)),
        post_times: std::sync::Arc::clone(&post_times),
    };
    let endpoint = otlp::Endpoint::parse("http://localhost:4318").unwrap().unwrap();
    let config = otlp::Config {
        batch_size: 2,
        flush_interval: Duration::from_millis(300),
        request_timeout: Duration::from_secs(2),
        queue_capacity: 20,
        shutdown_wait: Duration::from_secs(1),
    };
    let exporter = otlp::Exporter::spawn(endpoint, transport, config).unwrap();
    for index in 0..2_u64 {
        exporter.enqueue(Line {
            time_unix_ms: index,
            record: Record::SessionStart,
        });
    }
    started_rx.recv_timeout(Duration::from_secs(1)).unwrap();

    for index in 2..5_u64 {
        exporter.enqueue(Line {
            time_unix_ms: index,
            record: Record::SessionStart,
        });
    }
    std::thread::sleep(Duration::from_millis(320));
    let released_at = std::time::Instant::now();
    release_tx.send(()).unwrap();

    for _ in 0..100 {
        if post_times.lock().unwrap().len() >= 3 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let times = post_times.lock().unwrap().clone();
    exporter.flush_and_stop();
    assert_eq!(times.len(), 3, "two size batches and one timed remainder");
    let delay_after_release = times[2].saturating_duration_since(released_at);
    assert!(
        delay_after_release < Duration::from_millis(150),
        "remaining record flushed from its original queue time, not a fresh 300ms interval: {delay_after_release:?}"
    );
}

#[test]
fn only_a_collector_on_this_machine_counts_as_loopback() {
    for (line, loopback) in [
        ("http://localhost:4318", true),
        ("http://LOCALHOST", true),
        ("http://127.0.0.5:4318/base", true),
        ("http://[::1]:4318", true),
        ("http://192.168.1.4:4318", false),
        ("https://localhost.example.org", false),
    ] {
        let endpoint = otlp::Endpoint::parse(line).unwrap().unwrap();
        assert_eq!(endpoint.is_loopback(), loopback, "{line}");
    }
}

fn fake_curl(script: &str) -> (tempfile::TempDir, otlp::CurlTransport) {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tempfile::tempdir().unwrap();
    let program = root.path().join("curl");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    (root, otlp::CurlTransport::program_at(program))
}

#[test]
fn a_proxy_is_bypassed_only_for_a_collector_on_this_machine() {
    use otlp::Transport as _;
    let (root, curl) = fake_curl("cat >/dev/null; printf '%s\\n' \"$@\" >\"$0.args\"; printf 200");
    for (line, bypassed) in [
        ("http://localhost:4318", true),
        ("http://collector.example", false),
    ] {
        let endpoint = otlp::Endpoint::parse(line).unwrap().unwrap();
        curl.post(
            &endpoint,
            "{}",
            Duration::from_secs(5),
            &core::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
        let args = std::fs::read_to_string(root.path().join("curl.args")).unwrap();
        assert_eq!(args.contains("--noproxy\n*\n"), bypassed, "{args}");
    }
}

#[test]
fn a_curl_that_outlives_the_request_limit_is_killed() {
    use otlp::Transport as _;
    let (_root, curl) = fake_curl("exec sleep 30");
    let endpoint = otlp::Endpoint::parse("http://localhost:4318").unwrap().unwrap();
    let started = std::time::Instant::now();
    let result = curl.post(
        &endpoint,
        "{}",
        Duration::from_millis(100),
        &core::sync::atomic::AtomicBool::new(false),
    );
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn the_shipped_limits_are_the_documented_ones() {
    assert_eq!(
        otlp::Config::default(),
        otlp::Config {
            batch_size: 100,
            flush_interval: Duration::from_secs(5),
            request_timeout: Duration::from_secs(5),
            queue_capacity: 1_000,
            shutdown_wait: Duration::from_secs(1),
        }
    );
}
