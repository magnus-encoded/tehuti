#![cfg(test)]

use core::time::Duration;
use proptest::{prelude::*, strategy::ValueTree as _, test_runner::TestRunner};
use smithay::reexports::wayland_server::Display;
use std::path::PathBuf;
use tehuti::{
    display_mode_store::Store,
    modality_log::{FileSink, Line, Record, Recorder, SpeechOutcome, Stamp},
    speech::{
        resolver::{ApiKey, OptIn, Resolver, Transport},
        resolver_worker::{Link, Reply, Worker},
    },
    state::Compositor,
};
use tehuti_core::{
    controller::Input as PadInput,
    speech::{SpeechFailure, SpeechInput, resolver::Answer},
};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Quiet,
    Recording,
    Writing,
    Held,
    Ran,
    Unmatched,
    TooShort,
    Failed,
    Dropped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    TalkPressed,
    ReleasedEarly,
    Released,
    CommandWritten,
    WordsWritten,
    WritingFailed,
    ModelPicked,
    ModelUnsure,
    ModelDeclined,
    ModelSilent,
    OlderAnswer,
    NewerPhrase,
    FocusMoved,
    PadLost,
    SessionEnded,
}

const TABLE: [(Stage, Step, Stage); 20] = [
    (Stage::Quiet, Step::TalkPressed, Stage::Recording),
    (Stage::Recording, Step::ReleasedEarly, Stage::TooShort),
    (Stage::Recording, Step::Released, Stage::Writing),
    (Stage::Recording, Step::FocusMoved, Stage::Dropped),
    (Stage::Recording, Step::PadLost, Stage::Dropped),
    (Stage::Writing, Step::CommandWritten, Stage::Ran),
    (Stage::Writing, Step::WordsWritten, Stage::Held),
    (Stage::Writing, Step::WritingFailed, Stage::Failed),
    (Stage::Writing, Step::TalkPressed, Stage::Dropped),
    (Stage::Writing, Step::FocusMoved, Stage::Dropped),
    (Stage::Writing, Step::PadLost, Stage::Dropped),
    (Stage::Held, Step::ModelPicked, Stage::Ran),
    (Stage::Held, Step::ModelUnsure, Stage::Unmatched),
    (Stage::Held, Step::ModelDeclined, Stage::Unmatched),
    (Stage::Held, Step::ModelSilent, Stage::Unmatched),
    (Stage::Held, Step::NewerPhrase, Stage::Unmatched),
    (Stage::Held, Step::TalkPressed, Stage::Unmatched),
    (Stage::Held, Step::FocusMoved, Stage::Unmatched),
    (Stage::Held, Step::PadLost, Stage::Unmatched),
    (Stage::Held, Step::SessionEnded, Stage::Unmatched),
];

impl Stage {
    const fn name(self) -> &'static str {
        match self {
            Self::Quiet => "[*]",
            Self::Recording => "recording",
            Self::Writing => "writing",
            Self::Held => "held",
            Self::Ran => "ran",
            Self::Unmatched => "unmatched",
            Self::TooShort => "too_short",
            Self::Failed => "failed",
            Self::Dropped => "dropped",
        }
    }

    const fn line(self) -> Option<SpeechOutcome> {
        match self {
            Self::Ran => Some(SpeechOutcome::Matched),
            Self::Unmatched => Some(SpeechOutcome::Unmatched),
            Self::Quiet
            | Self::Recording
            | Self::Writing
            | Self::Held
            | Self::TooShort
            | Self::Failed
            | Self::Dropped => None,
        }
    }

    const fn notice(self) -> Option<&'static str> {
        match self {
            Self::TooShort => Some("HOLD TO TALK"),
            Self::Failed => Some("SPEECH FAILED"),
            Self::Quiet
            | Self::Recording
            | Self::Writing
            | Self::Held
            | Self::Ran
            | Self::Unmatched
            | Self::Dropped => None,
        }
    }

    const fn is_end(self) -> bool {
        matches!(
            self,
            Self::Ran | Self::Unmatched | Self::TooShort | Self::Failed | Self::Dropped
        )
    }
}

impl Step {
    const fn name(self) -> &'static str {
        match self {
            Self::TalkPressed => "talk button pressed",
            Self::ReleasedEarly => "released within 300 ms",
            Self::Released => "released",
            Self::CommandWritten => "text is a command",
            Self::WordsWritten => "text is no command",
            Self::WritingFailed => "writing failed",
            Self::ModelPicked => "model picks a command",
            Self::ModelUnsure => "model is unsure",
            Self::ModelDeclined => "model declines",
            Self::ModelSilent => "model does not answer in time",
            Self::OlderAnswer => "answer to an older phrase",
            Self::NewerPhrase => "a newer phrase comes in",
            Self::FocusMoved => "focus moves",
            Self::PadLost => "controller disconnects",
            Self::SessionEnded => "session ends",
        }
    }
}

const APPS: [&str; 2] = ["notes", "letters"];
const COMMAND: &str = "other phrase";
const SURE: u16 = 950;
const UNSURE: u16 = 600;
const FAILURE_NOTICES: [&str; 5] = [
    "HOLD TO TALK",
    "SPEECH FAILED",
    "MIC SILENT",
    "NO MICROPHONE",
    "RECORDER FAILED",
];
const WORDS: &str = "zebra quartz umbrella";
const DOCUMENT: &str = include_str!("../../../docs/spoken-phrases.md");

struct NoModel;

impl Transport for NoModel {
    fn post(&self, _: &ApiKey, _: &str, _: Duration) -> std::io::Result<String> {
        Err(std::io::ErrorKind::NotConnected.into())
    }
}

struct Desktop {
    compositor: Compositor,
    _display: Display<Compositor>,
    _root: tempfile::TempDir,
    log: PathBuf,
    app: usize,
    talk_down: bool,
    presses: u64,
    asked: u64,
}

impl Desktop {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.use_driver_clock();
        compositor.reload_contexts(Ok(APPS
            .map(|app| {
                let source =
                    format!("app_id = '{app}'\n[buttons]\n[speech]\n'{COMMAND}' = {{ notify = 'other' }}\n");
                tehuti_protocol::parse_context(&source).unwrap()
            })
            .to_vec()));
        let log = root.path().join("modality.jsonl");
        compositor.set_modality_log(Recorder::start(
            FileSink::open(log.clone(), FileSink::DEFAULT_CAP_BYTES).unwrap(),
            Stamp {
                elapsed: Duration::ZERO,
                unix_ms: 1,
            },
        ));
        let opt_in = OptIn::stored_at(Store::new(root.path().join("resolver")));
        opt_in.set(true).unwrap();
        let resolver = Resolver::new(NoModel, ApiKey::new("key".into()));
        let worker = Worker::spawn(resolver, |_| true).unwrap();
        compositor.set_speech_resolver(Link::new(worker, opt_in, None));
        compositor.speech_input(SpeechInput::Available);
        let mut desktop = Self {
            compositor,
            _display: display,
            _root: root,
            log,
            app: 0,
            talk_down: false,
            presses: 0,
            asked: 0,
        };
        desktop.focus();
        desktop
    }

    fn focus(&mut self) {
        self.compositor.handle(&Event::Focus {
            app_id: APPS.get(self.app).map(|app| (*app).into()),
            title: String::new(),
        });
    }

    fn talk(&mut self, state: ButtonState) {
        self.compositor.controller_input(PadInput::Event(Event::Button {
            name: ButtonName::Record,
            state,
        }));
        self.talk_down = state == ButtonState::Pressed;
    }

    const fn session(&self) -> u64 {
        self.presses.saturating_sub(1)
    }

    fn write(&mut self, words: &str) {
        self.compositor.speech_input(SpeechInput::Transcript {
            session: self.session(),
            text: Text::new(words.into()).unwrap(),
        });
    }

    fn answer(&mut self, number: u64, confidence: Option<u16>) {
        self.compositor.resolver_replied(&Reply {
            number,
            answer: confidence.map(|confidence| Answer {
                command: COMMAND.into(),
                confidence,
                ranked: Vec::new(),
            }),
        });
    }

    const fn possible(&self, step: Step) -> bool {
        match step {
            Step::TalkPressed => !self.talk_down,
            Step::ReleasedEarly | Step::Released => self.talk_down,
            Step::CommandWritten
            | Step::WordsWritten
            | Step::WritingFailed
            | Step::ModelPicked
            | Step::ModelUnsure
            | Step::ModelDeclined
            | Step::ModelSilent
            | Step::OlderAnswer
            | Step::NewerPhrase
            | Step::FocusMoved
            | Step::PadLost
            | Step::SessionEnded => true,
        }
    }

    fn perform(&mut self, step: Step) {
        match step {
            Step::TalkPressed => {
                self.presses = self.presses.saturating_add(1);
                self.talk(ButtonState::Pressed);
            }
            Step::ReleasedEarly => self.talk(ButtonState::Released),
            Step::Released => {
                self.compositor.handle(&Event::Tick {
                    elapsed: Duration::from_millis(300),
                });
                self.talk(ButtonState::Released);
            }
            Step::CommandWritten => self.write(COMMAND),
            Step::WordsWritten => self.write(WORDS),
            Step::WritingFailed => self.compositor.speech_input(SpeechInput::Failed {
                session: self.session(),
                reason: SpeechFailure::Transcription,
            }),
            Step::ModelPicked => self.answer(self.asked, Some(SURE)),
            Step::ModelUnsure => self.answer(self.asked, Some(UNSURE)),
            Step::ModelDeclined => self.answer(self.asked, None),
            Step::ModelSilent => self.compositor.abandon_stale_resolver(
                std::time::Instant::now()
                    .checked_add(Duration::from_secs(2))
                    .unwrap(),
                Duration::from_secs(1),
            ),
            Step::OlderAnswer => self.answer(self.asked.saturating_sub(1), Some(SURE)),
            Step::NewerPhrase => self.compositor.say(Text::new(COMMAND.into()).unwrap()),
            Step::FocusMoved => {
                self.app = 1_usize.saturating_sub(self.app);
                self.focus();
            }
            Step::PadLost => {
                self.compositor.speech_input(SpeechInput::Disconnected);
                self.compositor.controller_input(PadInput::Disconnected);
                self.compositor.controller_input(PadInput::Reconnected);
                self.talk_down = false;
            }
            Step::SessionEnded => drop(self.compositor.end_modality_log()),
        }
    }

    fn stages(&self) -> Vec<Stage> {
        let capture = self.compositor.speech_capture();
        [
            (capture.recording().is_some(), Stage::Recording),
            (capture.writing().is_some(), Stage::Writing),
            (self.compositor.speech_resolver_waiting(), Stage::Held),
        ]
        .into_iter()
        .filter_map(|(present, stage)| present.then_some(stage))
        .collect()
    }

    fn failure_notice(&self) -> Option<String> {
        self.compositor
            .visible_notice_text()
            .filter(|text| FAILURE_NOTICES.contains(&text.as_str()))
    }

    fn let_notices_expire(&mut self) {
        if !self.talk_down {
            self.compositor.handle(&Event::Tick {
                elapsed: Duration::from_secs(4),
            });
        }
    }

    fn lines(&self) -> Vec<SpeechOutcome> {
        std::fs::read_to_string(&self.log)
            .unwrap()
            .lines()
            .filter_map(|line| match serde_json::from_str::<Line>(line).unwrap().record {
                Record::Speech { outcome, .. } => Some(outcome),
                Record::SessionStart
                | Record::SessionEnd
                | Record::Input { .. }
                | Record::Fallback { .. }
                | Record::GuideChord { .. }
                | Record::LevelChanged { .. }
                | Record::SurfaceOpened { .. } => None,
            })
            .collect()
    }
}

#[derive(Default)]
struct Played {
    rows: Vec<usize>,
    accepted: usize,
    lines: usize,
}

fn play(steps: &[Step]) -> Result<Played, String> {
    let mut desktop = Desktop::new();
    let mut played = Played::default();
    let mut stage = Stage::Quiet;
    let mut lines = Vec::new();
    for (index, step) in steps.iter().copied().chain([Step::SessionEnded]).enumerate() {
        if !desktop.possible(step) {
            continue;
        }
        let writing = desktop.compositor.speech_capture().writing().is_some();
        if writing && matches!(step, Step::CommandWritten | Step::WordsWritten) {
            played.accepted = played.accepted.saturating_add(1);
        }
        desktop.perform(step);
        let mut notice = None;
        while let Some((row, (_, _, next))) = TABLE
            .iter()
            .enumerate()
            .find(|(_, (from, cause, _))| (*from, *cause) == (stage, step))
        {
            played.rows.push(row);
            stage = *next;
            if stage == Stage::Held {
                desktop.asked = desktop.asked.saturating_add(1);
            }
            if !stage.is_end() {
                break;
            }
            lines.extend(stage.line());
            notice = stage.notice();
            stage = Stage::Quiet;
        }
        let expected: Vec<Stage> = (stage != Stage::Quiet).then_some(stage).into_iter().collect();
        let found = desktop.stages();
        if found != expected {
            return Err(format!(
                "step {index} {step:?}: the table says {expected:?}, the desktop {found:?}"
            ));
        }
        let logged = desktop.lines();
        if logged != lines {
            return Err(format!(
                "step {index} {step:?}: the table gives the lines {lines:?}, the log has {logged:?}"
            ));
        }
        let shown = desktop.failure_notice();
        if shown.as_deref() != notice {
            return Err(format!(
                "step {index} {step:?}: the table shows {notice:?}, the desktop {shown:?}"
            ));
        }
        desktop.let_notices_expire();
    }
    played.lines = desktop.lines().len();
    Ok(played)
}

fn orders(length: core::ops::Range<usize>) -> impl Strategy<Value = Vec<Step>> {
    let step = prop_oneof![
        4 => Just(Step::TalkPressed),
        1 => Just(Step::ReleasedEarly),
        5 => Just(Step::Released),
        2 => Just(Step::CommandWritten),
        6 => Just(Step::WordsWritten),
        1 => Just(Step::WritingFailed),
        1 => Just(Step::ModelPicked),
        1 => Just(Step::ModelUnsure),
        1 => Just(Step::ModelDeclined),
        1 => Just(Step::ModelSilent),
        1 => Just(Step::OlderAnswer),
        1 => Just(Step::NewerPhrase),
        1 => Just(Step::FocusMoved),
        1 => Just(Step::PadLost),
    ];
    prop::collection::vec(step, length)
}

fn diagram() -> String {
    let arrows = TABLE
        .iter()
        .map(|(from, cause, next)| format!("    {} --> {}: {}\n", from.name(), next.name(), cause.name()));
    let ends = [
        Stage::Ran,
        Stage::Unmatched,
        Stage::TooShort,
        Stage::Failed,
        Stage::Dropped,
    ]
    .map(|end| format!("    {} --> [*]\n", end.name()));
    format!(
        "```mermaid\nstateDiagram-v2\n{}{}```\n",
        arrows.collect::<String>(),
        ends.concat()
    )
}

#[test]
fn the_life_of_a_phrase_follows_its_table() {
    TestRunner::new(ProptestConfig {
        cases: 64,
        failure_persistence: None,
        ..ProptestConfig::default()
    })
    .run(&orders(1..40), |steps| {
        play(&steps).map(drop).map_err(TestCaseError::fail)
    })
    .unwrap();
}

#[test]
fn every_counted_phrase_ends_once() {
    TestRunner::new(ProptestConfig {
        cases: 32,
        failure_persistence: None,
        ..ProptestConfig::default()
    })
    .run(&orders(1..40), |steps| {
        let played = play(&steps).map_err(TestCaseError::fail)?;
        prop_assert_eq!(played.lines, played.accepted);
        Ok(())
    })
    .unwrap();
}

#[test]
fn every_row_of_the_phrase_table_is_reached() {
    let mut runner = TestRunner::deterministic();
    let ends_while_held = vec![Step::TalkPressed, Step::Released, Step::WordsWritten];
    let reached: Vec<usize> = (0..64)
        .map(|_| orders(40..80).new_tree(&mut runner).unwrap().current())
        .chain([ends_while_held])
        .flat_map(|steps| play(&steps).unwrap().rows)
        .collect();
    let missed: Vec<_> = TABLE
        .iter()
        .enumerate()
        .filter(|(row, _)| !reached.contains(row))
        .collect();
    assert!(missed.is_empty(), "no run reached {missed:?}");
}

#[test]
fn the_phrase_diagram_matches_its_table() {
    let expected = diagram();
    assert!(
        DOCUMENT.contains(&expected),
        "docs/spoken-phrases.md needs this diagram:\n{expected}"
    );
}
