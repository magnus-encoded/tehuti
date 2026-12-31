use super::{ClientCommand, ClientReply, Command, Session, harness, run_client};
use core::fmt::Write as _;
use proptest::{prelude::*, strategy::ValueTree as _, test_runner::TestRunner};
use std::{
    io::{BufRead as _, BufReader, Write as _},
    os::unix::net::{UnixListener, UnixStream},
    process::Child,
    sync::{Arc, mpsc},
};
use tehuti::state::ClientState;
use tehuti_protocol::{ButtonName, parse_context};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Open,
    Closing,
    Asking,
    OfferForce,
    OfferWait,
    Gone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    CloseAsked,
    WindowGoes,
    QuestionOpens,
    QuestionGoes,
    EarlierDialogGoes,
    WindowUsed,
    TenSecondsPass,
    WaitPicked,
    ForceQuitPicked,
    ForceQuitPickedAtOnce,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Program {
    Any,
    Separate,
    Shared,
}

const TABLE: [(Stage, Step, Program, Stage); 17] = [
    (Stage::Open, Step::CloseAsked, Program::Any, Stage::Closing),
    (Stage::Open, Step::WindowGoes, Program::Any, Stage::Gone),
    (Stage::Closing, Step::WindowGoes, Program::Any, Stage::Gone),
    (Stage::Closing, Step::QuestionOpens, Program::Any, Stage::Asking),
    (Stage::Closing, Step::WindowUsed, Program::Any, Stage::Open),
    (
        Stage::Closing,
        Step::TenSecondsPass,
        Program::Separate,
        Stage::OfferForce,
    ),
    (
        Stage::Closing,
        Step::TenSecondsPass,
        Program::Shared,
        Stage::OfferWait,
    ),
    (Stage::Asking, Step::QuestionGoes, Program::Any, Stage::Open),
    (Stage::Asking, Step::WindowUsed, Program::Any, Stage::Open),
    (Stage::Asking, Step::WindowGoes, Program::Any, Stage::Gone),
    (Stage::OfferForce, Step::WaitPicked, Program::Any, Stage::Closing),
    (
        Stage::OfferForce,
        Step::ForceQuitPicked,
        Program::Any,
        Stage::Gone,
    ),
    (
        Stage::OfferForce,
        Step::QuestionOpens,
        Program::Any,
        Stage::Asking,
    ),
    (Stage::OfferForce, Step::WindowGoes, Program::Any, Stage::Gone),
    (Stage::OfferWait, Step::WaitPicked, Program::Any, Stage::Open),
    (Stage::OfferWait, Step::QuestionOpens, Program::Any, Stage::Asking),
    (Stage::OfferWait, Step::WindowGoes, Program::Any, Stage::Gone),
];

impl Stage {
    const fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closing => "closing",
            Self::Asking => "asking",
            Self::OfferForce => "offer_force_quit",
            Self::OfferWait => "offer_wait",
            Self::Gone => "gone",
        }
    }

    const fn answers(self) -> &'static [&'static str] {
        match self {
            Self::OfferForce => &["Wait", "Force quit"],
            Self::OfferWait => &["Wait"],
            Self::Open | Self::Closing | Self::Asking | Self::Gone => &[],
        }
    }

    const fn notice(self) -> Option<&'static str> {
        match self {
            Self::Closing | Self::Asking | Self::OfferForce | Self::OfferWait => Some("Closing Draft"),
            Self::Open | Self::Gone => None,
        }
    }

    const fn offers(self) -> bool {
        matches!(self, Self::OfferForce | Self::OfferWait)
    }
}

impl Step {
    const fn name(self) -> &'static str {
        match self {
            Self::CloseAsked => "close asked for",
            Self::WindowGoes => "window goes",
            Self::QuestionOpens => "application asks a question",
            Self::QuestionGoes => "question goes",
            Self::EarlierDialogGoes => "earlier dialog goes",
            Self::WindowUsed => "window is used",
            Self::TenSecondsPass => "ten seconds pass",
            Self::WaitPicked => "Wait picked",
            Self::ForceQuitPicked => "Force quit picked",
            Self::ForceQuitPickedAtOnce => "Force quit picked as it appears",
        }
    }
}

impl Program {
    const fn condition(self) -> &'static str {
        match self {
            Self::Any => "",
            Self::Separate => ", program known",
            Self::Shared => ", program not known",
        }
    }
}

const WINDOW: &str = "org.example.Document";
const DOCUMENT: &str = include_str!("../../../../docs/closing-windows.md");
const CONTROL: &str = "TEHUTI_CLOSING_CLIENT";

struct SeparateClient {
    child: Child,
    control: UnixStream,
    replies: mpsc::Receiver<String>,
}

impl Drop for SeparateClient {
    fn drop(&mut self) {
        let _killed = self.child.kill();
        let _waited = self.child.wait();
    }
}

impl SeparateClient {
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn start(session: &mut Session) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("display");
        let listener = UnixListener::bind(&path).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "window_closing::the_close_of_a_window_follows_its_table",
            ])
            .env(CONTROL, &path)
            .spawn()
            .unwrap();
        let (server, _) = listener.accept().unwrap();
        let (control, _) = listener.accept().unwrap();
        let _handle = session
            .display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let (notifier, replies) = session.harness.channel();
        let reader = BufReader::new(control.try_clone().unwrap());
        let _reader = std::thread::spawn(move || {
            for line in reader.lines().map_while(Result::ok) {
                if notifier.send(line).is_err() {
                    break;
                }
            }
        });
        let client = Self {
            child,
            control,
            replies,
        };
        let _ready = client.reply(session);
        client
    }

    fn reply(&self, session: &mut Session) -> String {
        let mut received = None;
        session
            .harness
            .serve_turns(&mut session.display, &mut session.compositor, |compositor| {
                compositor.space.refresh();
                received = self.replies.try_recv().ok();
                received.is_some()
            });
        received.unwrap()
    }

    fn ask(&mut self, session: &mut Session, request: &str) -> String {
        writeln!(self.control, "{request}").unwrap();
        self.reply(session)
    }
}

fn obey_control(path: std::ffi::OsString) {
    let stream = UnixStream::connect(&path).unwrap();
    let mut control = UnixStream::connect(&path).unwrap();
    let requests = BufReader::new(control.try_clone().unwrap());
    let (send, commands) = mpsc::channel();
    let (notifier, replies) = harness::silent_channel();
    let relay = std::thread::spawn(move || {
        let _ready = replies.recv().unwrap();
        writeln!(control, "ready").unwrap();
        for line in requests.lines().map_while(Result::ok) {
            let words: Vec<_> = line.split('|').collect();
            let command = match words.as_slice() {
                ["open", app_id, title] => ClientCommand::OpenWindow {
                    app_id: (*app_id).into(),
                    title: (*title).into(),
                    colour: [20, 40, 220, 255],
                },
                ["close", app_id] => ClientCommand::CloseWindow {
                    app_id: (*app_id).into(),
                },
                _ => ClientCommand::Snapshot,
            };
            send.send(command).unwrap();
            let answer = match replies.recv().unwrap() {
                ClientReply::Done => 0,
                ClientReply::Snapshot(snapshot) => snapshot.close_requests.len(),
            };
            writeln!(control, "{answer}").unwrap();
        }
    });
    run_client(stream, &commands, &notifier);
    relay.join().unwrap();
}

struct Desktop {
    separate: Option<SeparateClient>,
    session: Session,
    question: Option<String>,
    earlier: Vec<String>,
    opened: usize,
    asked: usize,
    just_offered: bool,
}

impl Desktop {
    fn new(program: Program) -> Self {
        let mut session = Session::start();
        session.compositor.set_contexts(vec![
            parse_context(&format!(
                "app_id = '{WINDOW}'\n[buttons]\nwest = {{ close = 'focused' }}\nsouth = {{ key = 'enter' }}\n"
            ))
            .unwrap(),
        ]);
        let separate = (program == Program::Separate).then(|| SeparateClient::start(&mut session));
        let mut desktop = Self {
            separate,
            session,
            question: None,
            earlier: Vec::new(),
            opened: 0,
            asked: 0,
            just_offered: false,
        };
        desktop.open_window(WINDOW, "Draft");
        desktop
    }

    fn open_window(&mut self, app_id: &str, title: &str) {
        if let Some(client) = &mut self.separate {
            let _done = client.ask(&mut self.session, &format!("open|{app_id}|{title}"));
        } else {
            self.session.open_window(app_id, title, [20, 40, 220, 255]);
        }
    }

    fn close_window(&mut self, app_id: &str) {
        if let Some(client) = &mut self.separate {
            let _done = client.ask(&mut self.session, &format!("close|{app_id}"));
        } else {
            self.session.close_window(app_id);
        }
    }

    fn close_requests(&mut self) -> usize {
        if let Some(client) = &mut self.separate {
            client.ask(&mut self.session, "requests").parse().unwrap()
        } else {
            self.session.client_snapshot().close_requests.len()
        }
    }

    fn focus_window(&mut self) {
        for _ in 0..=self.dialogs() {
            self.session
                .compositor
                .apply_layout_command(Command::FocusColumnLeft);
        }
    }

    fn dialogs(&self) -> usize {
        self.earlier
            .len()
            .saturating_add(usize::from(self.question.is_some()))
    }

    const fn possible(&self, stage: Stage, step: Step) -> bool {
        match step {
            Step::CloseAsked | Step::WindowUsed => !stage.offers(),
            Step::WindowGoes | Step::TenSecondsPass => true,
            Step::QuestionOpens => self.asked > 0 && self.question.is_none(),
            Step::QuestionGoes => self.question.is_some(),
            Step::EarlierDialogGoes => !self.earlier.is_empty(),
            Step::WaitPicked => stage.offers(),
            Step::ForceQuitPicked => matches!(stage, Stage::OfferForce),
            Step::ForceQuitPickedAtOnce => matches!(stage, Stage::OfferForce) && self.just_offered,
        }
    }

    fn perform(&mut self, step: Step) {
        match step {
            Step::CloseAsked => {
                self.focus_window();
                self.session.tap(ButtonName::West);
            }
            Step::WindowGoes => self.close_window(WINDOW),
            Step::QuestionOpens => {
                self.opened = self.opened.saturating_add(1);
                let app_id = format!("org.example.Question{}", self.opened);
                self.open_window(&app_id, "Save changes?");
                self.question = Some(app_id);
            }
            Step::QuestionGoes => {
                let app_id = self.question.take().unwrap();
                self.close_window(&app_id);
            }
            Step::EarlierDialogGoes => {
                let app_id = self.earlier.remove(0);
                self.close_window(&app_id);
            }
            Step::WindowUsed => {
                self.focus_window();
                self.session.tap(ButtonName::South);
            }
            Step::TenSecondsPass => self.session.advance(10_000),
            Step::WaitPicked => self.session.tap(ButtonName::South),
            Step::ForceQuitPicked => {
                self.session.advance(500);
                self.session.tap(ButtonName::West);
                self.session.harness.serve_turns(
                    &mut self.session.display,
                    &mut self.session.compositor,
                    |state| super::count_windows(&state.layout_snapshot()) == 0,
                );
                self.question = None;
                self.earlier.clear();
            }
            Step::ForceQuitPickedAtOnce => self.session.tap(ButtonName::West),
        }
        self.session.advance(1);
    }

    fn difference(&mut self, stage: Stage) -> Option<String> {
        let notice = self.session.compositor.visible_notice_text();
        if notice.as_deref() != stage.notice() {
            return Some(format!("the desktop shows {notice:?}"));
        }
        let answers = self.session.answers();
        if answers != stage.answers() {
            return Some(format!("the desktop offers {answers:?}"));
        }
        let windows = self.session.total_open_windows();
        let expected = self.dialogs().saturating_add(usize::from(stage != Stage::Gone));
        if windows != expected {
            return Some(format!("{windows} windows are open, not {expected}"));
        }
        if stage == Stage::Gone {
            return None;
        }
        let requests = self.close_requests();
        (requests != self.asked)
            .then(|| format!("the client got {requests} close requests, not {}", self.asked))
    }
}

fn play(program: Program, steps: &[Step]) -> Result<Vec<usize>, String> {
    let mut desktop = Desktop::new(program);
    let mut rows = Vec::new();
    let mut stage = Stage::Open;
    for (index, step) in steps.iter().copied().enumerate() {
        if !desktop.possible(stage, step) {
            continue;
        }
        desktop.perform(step);
        let row = TABLE.iter().position(|(from, cause, runs, _)| {
            (*from, *cause) == (stage, step) && [Program::Any, program].contains(runs)
        });
        if let Some(row) = row {
            rows.push(row);
            if stage == Stage::Open && step == Step::CloseAsked {
                desktop.asked = desktop.asked.saturating_add(1);
            }
            stage = TABLE[row].3;
        }
        desktop.just_offered = match step {
            Step::TenSecondsPass => row.is_some(),
            Step::ForceQuitPickedAtOnce => true,
            Step::CloseAsked
            | Step::WindowGoes
            | Step::QuestionOpens
            | Step::QuestionGoes
            | Step::EarlierDialogGoes
            | Step::WindowUsed
            | Step::WaitPicked
            | Step::ForceQuitPicked => false,
        };
        if stage != Stage::Asking {
            desktop.earlier.extend(desktop.question.take());
        }
        if let Some(difference) = desktop.difference(stage) {
            return Err(format!(
                "step {index} {step:?}: the table says {stage:?}, {difference}"
            ));
        }
        if stage == Stage::Gone {
            break;
        }
    }
    Ok(rows)
}

fn orders(length: core::ops::Range<usize>) -> impl Strategy<Value = Vec<Step>> {
    let step = prop_oneof![
        8 => Just(Step::CloseAsked),
        1 => Just(Step::WindowGoes),
        4 => Just(Step::QuestionOpens),
        3 => Just(Step::QuestionGoes),
        3 => Just(Step::EarlierDialogGoes),
        3 => Just(Step::WindowUsed),
        6 => Just(Step::TenSecondsPass),
        3 => Just(Step::WaitPicked),
        1 => Just(Step::ForceQuitPicked),
        3 => Just(Step::ForceQuitPickedAtOnce),
    ];
    prop::collection::vec(step, length)
}

fn diagram() -> String {
    let mut arrows = String::new();
    for (from, cause, program, next) in TABLE {
        writeln!(
            arrows,
            "    {} --> {}: {}{}",
            from.name(),
            next.name(),
            cause.name(),
            program.condition()
        )
        .unwrap();
    }
    format!("```mermaid\nstateDiagram-v2\n    [*] --> open\n{arrows}    gone --> [*]\n```\n")
}

#[test]
fn the_close_of_a_window_follows_its_table() {
    if let Some(path) = std::env::var_os(CONTROL) {
        obey_control(path);
        return;
    }
    for program in [Program::Separate, Program::Shared] {
        TestRunner::new(ProptestConfig {
            cases: 48,
            failure_persistence: None,
            ..ProptestConfig::default()
        })
        .run(&orders(1..30), |steps| {
            play(program, &steps)
                .map(drop)
                .map_err(|reason| TestCaseError::fail(format!("{program:?} program, {reason}")))
        })
        .unwrap();
    }
}

#[test]
fn every_row_of_the_closing_table_is_reached() {
    let mut runner = TestRunner::deterministic();
    let mut reached = Vec::new();
    for program in [Program::Separate, Program::Shared] {
        for _ in 0..48 {
            let steps = orders(20..40).new_tree(&mut runner).unwrap().current();
            reached.extend(play(program, &steps).unwrap());
        }
    }
    let missed: Vec<_> = TABLE
        .iter()
        .enumerate()
        .filter(|(row, _)| !reached.contains(row))
        .collect();
    assert!(missed.is_empty(), "no run reached {missed:?}");
}

#[test]
fn the_closing_diagram_matches_its_table() {
    let expected = diagram();
    assert!(
        DOCUMENT.contains(&expected),
        "docs/closing-windows.md needs this diagram:\n{expected}"
    );
}
