#![cfg(test)]

use core::time::Duration;
use tehuti::{
    display_mode_store::Store,
    modality_log::{FileSink, Stamp},
    speech_log::{self, Context, Correction, Line, Outcome, Record, Said, SkipReason, TakeLog, report},
};

const DAY_MS: u64 = 86_400_000;

const fn stamp(millis: u64) -> Stamp {
    Stamp {
        elapsed: Duration::from_millis(millis),
        unix_ms: millis,
    }
}

fn context(app_id: &str) -> Context {
    Context {
        app_id: Some(app_id.to_owned()),
        context: Some(format!("{app_id}-context")),
        pad_layer: Some("base".to_owned()),
        held_buttons: vec!["left_trigger".to_owned()],
        hints_offered: 3,
        verbs_offered: 12,
        backend: Some(speech_log::Backend::Gpu),
        decode_ms: Some(240),
    }
}

const fn said(transcript: &str) -> Said<'_> {
    Said {
        transcript,
        secret_field: false,
    }
}

fn verb(name: &str) -> Outcome {
    Outcome::Verb {
        verb: name.to_owned(),
    }
}

fn records(lines: &[String]) -> Vec<Record> {
    lines
        .iter()
        .map(|line| serde_json::from_str::<Line>(line).map(|parsed| parsed.record))
        .collect::<Result<_, _>>()
        .unwrap()
}

fn corrections(lines: &[String]) -> Vec<(u64, Correction)> {
    records(lines)
        .into_iter()
        .filter_map(|record| match record {
            Record::Correction { take, correction } => Some((take, correction)),
            Record::Take { .. } => None,
        })
        .collect()
}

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

    let display = smithay::reexports::wayland_server::Display::<tehuti::state::Compositor>::new().unwrap();
    let log_path = root.path().join("speech.jsonl");
    std::fs::remove_file(&switch_path).unwrap();
    let mut compositor = tehuti::state::Compositor::new(&display.handle()).unwrap();
    compositor.load_speech_log(Store::new(switch_path.clone()), log_path.clone(), 7);
    say(&mut compositor, "zebra quartz umbrella");
    assert!(
        !log_path.exists(),
        "nothing is written while the switch is absent"
    );
    std::fs::write(&switch_path, "off\n").unwrap();
    compositor.load_speech_log(Store::new(switch_path.clone()), log_path.clone(), 7);
    say(&mut compositor, "zebra quartz umbrella");
    assert!(!log_path.exists(), "nothing is written while the switch is off");
    std::fs::write(&switch_path, "on\n").unwrap();
    compositor.load_speech_log(Store::new(switch_path), log_path.clone(), 7);
    say(&mut compositor, "zebra quartz umbrella");
    let text = std::fs::read_to_string(&log_path).unwrap();
    assert!(text.contains("zebra quartz umbrella"), "{text}");
}

fn say(compositor: &mut tehuti::state::Compositor, text: &str) {
    compositor.speech_input(tehuti_core::speech::SpeechInput::Transcript {
        session: 1,
        text: tehuti_protocol::Text::new(text.into()).unwrap(),
    });
}

#[test]
fn secret_fields_write_a_skip_reason_without_the_transcript() {
    let mut log = TakeLog::new(Vec::<String>::new(), 1);
    let _: u64 = log.take(
        context("browser"),
        Outcome::Dropped,
        Said {
            transcript: "hunter2 zebra password",
            secret_field: true,
        },
        false,
        stamp(0),
    );
    let lines = log.into_sink();
    let text = lines.join("\n");
    assert!(!text.contains("hunter2") && !text.contains("zebra"), "{text}");
    assert!(matches!(
        records(&lines).as_slice(),
        [Record::Take {
            transcript: None,
            transcript_skipped: Some(SkipReason::SecretField),
            ..
        }]
    ));
    assert!(text.contains("\"transcript_skipped\":\"secret_field\""), "{text}");
}

type Log = TakeLog<Vec<String>>;

fn new_log() -> Log {
    TakeLog::new(Vec::new(), 1)
}

fn take(log: &mut Log, app_id: &str, outcome: Outcome, words: &str, millis: u64) -> u64 {
    log.take(context(app_id), outcome, said(words), false, stamp(millis))
}

fn undo(log: &mut Log, millis: u64) -> u64 {
    log.take(context("editor"), verb("undo"), said("undo"), true, stamp(millis))
}

#[test]
fn corrections_are_scoped_to_the_target_and_ten_seconds() {
    let mut log = new_log();
    let editor = take(&mut log, "editor", verb("save"), "save it", 0);
    let browser = take(&mut log, "browser", verb("reload"), "reload", 1_000);
    let pad_verb = Correction::PadVerb {
        verb: "save as".into(),
    };
    let cancel = |takes: &mut Log, app_id: &str, millis: u64| {
        takes.correct(Some(app_id), Correction::Cancelled, stamp(millis))
    };
    assert_eq!(
        cancel(&mut log, "terminal", 2_000),
        None,
        "no take for this target"
    );
    assert_eq!(
        log.correct(Some("editor"), pad_verb.clone(), stamp(9_000)),
        Some(editor)
    );
    assert_eq!(cancel(&mut log, "editor", 10_001), None, "past the window");
    assert_eq!(cancel(&mut log, "browser", 11_000), Some(browser));
    let again = take(&mut log, "browser", verb("reload"), "Reload.", 30_000);
    let terminal = take(&mut log, "terminal", Outcome::Failed, "reload", 31_000);
    let _: u64 = take(&mut log, "browser", verb("reload"), "reload", 32_000);
    assert_eq!(
        corrections(&log.into_sink()),
        vec![
            (editor, pad_verb),
            (browser, Correction::Cancelled),
            (again, Correction::Repeated),
        ],
        "the repeat in the terminal is another target"
    );
    assert_ne!(terminal, again);
}

#[test]
fn one_spoken_undo_marks_only_the_latest_pending_take() {
    let mut log = new_log();
    let first = take(&mut log, "editor", verb("cut"), "cut line", 0);
    let second = take(&mut log, "editor", verb("paste"), "paste", 1_000);
    let spoken = undo(&mut log, 2_000);
    assert_eq!(corrections(&log.into_sink()), vec![(second, Correction::Undone)]);
    assert_ne!(first, second);
    assert_ne!(spoken, second);

    let mut again = new_log();
    let cut = take(&mut again, "editor", verb("cut"), "cut line", 0);
    let paste = take(&mut again, "editor", verb("paste"), "paste", 1_000);
    let _: u64 = undo(&mut again, 2_000);
    let _: u64 = undo(&mut again, 3_000);
    assert_eq!(
        corrections(&again.into_sink()),
        vec![(paste, Correction::Undone), (cut, Correction::Undone)],
        "each undo marks one take, the latest still pending"
    );
}

#[test]
fn osk_character_and_picked_word_edits_correct_dictated_takes() {
    let mut log = new_log();
    let dictated = take(&mut log, "chat", Outcome::Typed, "see you tomorow", 0);
    let word = Correction::OskWordEdit { edits: 1 };
    let characters = Correction::OskCharacterEdit { edits: 3 };
    assert_eq!(
        log.correct(Some("chat"), word.clone(), stamp(2_000)),
        Some(dictated)
    );
    assert_eq!(
        log.correct(Some("chat"), characters.clone(), stamp(4_000)),
        Some(dictated),
        "a word edit leaves the take open for more edits"
    );
    let lines = log.into_sink();
    assert_eq!(
        corrections(&lines),
        vec![(dictated, word), (dictated, characters)]
    );
    assert!(lines.iter().any(|line| line.contains("\"osk_character_edit\"")));
    assert!(lines.iter().any(|line| line.contains("\"osk_word_edit\"")));
}

type GroupSummary = (Option<String>, Vec<(u64, u64)>, u64);

fn summary(built: &report::Report) -> Vec<GroupSummary> {
    built
        .groups
        .iter()
        .map(|group| {
            let ranked = group
                .ranked
                .iter()
                .map(|ranked| (ranked.take, ranked.corrections))
                .collect();
            (group.app_id.clone(), ranked, group.takes)
        })
        .collect()
}

#[test]
fn corrected_transcripts_are_ranked_within_each_context() {
    let mut log = new_log();
    let once = take(&mut log, "editor", verb("save"), "save", 0);
    let _: Option<u64> = log.correct(Some("editor"), Correction::Cancelled, stamp(500));
    let thrice = take(&mut log, "editor", Outcome::Typed, "hello wold", 1_000);
    for edits in 1..=3 {
        let edit = Correction::OskCharacterEdit { edits };
        let _: Option<u64> = log.correct(Some("editor"), edit, stamp(1_500));
    }
    let _: u64 = take(&mut log, "editor", verb("close"), "close", 20_000);
    let browser = take(&mut log, "browser", verb("back"), "go back", 21_000);
    let _: Option<u64> = log.correct(Some("browser"), Correction::Undone, stamp(21_500));
    let lines = log.into_sink();
    let built = report::build(&report::parse(&lines.join("\n")).0, 0);
    assert_eq!(
        summary(&built),
        vec![
            (Some("editor".into()), vec![(thrice, 3), (once, 1)], 3),
            (Some("browser".into()), vec![(browser, 1)], 1),
        ]
    );
    let text = report::render(&built, 10);
    let hello = text.find("hello wold").unwrap();
    let save = text.find("  save").unwrap();
    assert!(hello < save, "{text}");
    assert!(text.contains("editor-context"), "{text}");
}

#[test]
fn old_takes_are_pruned_after_the_retention_days() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("speech.jsonl");
    let setting = Store::new(root.path().join("modality-log-retention-days"));
    assert_eq!(speech_log::retention_days(&setting), 7, "seven days by default");
    std::fs::write(root.path().join("modality-log-retention-days"), "3\n").unwrap();
    let days = speech_log::retention_days(&setting);
    assert_eq!(days, 3);
    let now = DAY_MS.saturating_mul(100);
    let mut log = TakeLog::new(
        FileSink::open(path.clone(), FileSink::DEFAULT_CAP_BYTES).unwrap(),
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
            context("editor"),
            Outcome::Typed,
            said(words),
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
}
