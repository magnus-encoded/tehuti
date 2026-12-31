use super::{Command, Session};
use core::fmt::Write as _;
use proptest::{prelude::*, strategy::ValueTree as _, test_runner::TestRunner};
use tehuti_core::{controller::Input, speech::SpeechInput};
use tehuti_protocol::{ButtonName, ButtonState, Event, parse_context};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Game,
    TakenBack,
    FocusGap,
    OtherWindow,
    NoWindow,
    GameColumns,
    TakenBackColumns,
    OtherColumns,
    NoWindowColumns,
    Menu,
    CommandList,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    GameFocused,
    OtherFocused,
    FocusLeaves,
    HalfSecondPasses,
    ViewHeld,
    ViewTapped,
    GuideTapped,
    GuideHeld,
    ListAsked,
    BackPressed,
    PadLost,
    GameEnds,
}

const TABLE: [(Stage, Step, Stage); 49] = [
    (Stage::Game, Step::OtherFocused, Stage::OtherWindow),
    (Stage::Game, Step::FocusLeaves, Stage::FocusGap),
    (Stage::Game, Step::ViewHeld, Stage::TakenBack),
    (Stage::Game, Step::GuideTapped, Stage::GameColumns),
    (Stage::Game, Step::GuideHeld, Stage::Menu),
    (Stage::Game, Step::ListAsked, Stage::CommandList),
    (Stage::Game, Step::GameEnds, Stage::OtherWindow),
    (Stage::TakenBack, Step::OtherFocused, Stage::OtherWindow),
    (Stage::TakenBack, Step::FocusLeaves, Stage::NoWindow),
    (Stage::TakenBack, Step::ViewHeld, Stage::Game),
    (Stage::TakenBack, Step::GuideTapped, Stage::TakenBackColumns),
    (Stage::TakenBack, Step::PadLost, Stage::Game),
    (Stage::TakenBack, Step::GameEnds, Stage::OtherWindow),
    (Stage::FocusGap, Step::GameFocused, Stage::Game),
    (Stage::FocusGap, Step::OtherFocused, Stage::OtherWindow),
    (Stage::FocusGap, Step::HalfSecondPasses, Stage::NoWindow),
    (Stage::FocusGap, Step::ViewHeld, Stage::NoWindow),
    (Stage::FocusGap, Step::GuideTapped, Stage::NoWindowColumns),
    (Stage::FocusGap, Step::GameEnds, Stage::NoWindow),
    (Stage::OtherWindow, Step::GameFocused, Stage::Game),
    (Stage::OtherWindow, Step::FocusLeaves, Stage::NoWindow),
    (Stage::OtherWindow, Step::GuideTapped, Stage::OtherColumns),
    (Stage::NoWindow, Step::GameFocused, Stage::Game),
    (Stage::NoWindow, Step::OtherFocused, Stage::OtherWindow),
    (Stage::NoWindow, Step::GuideTapped, Stage::NoWindowColumns),
    (Stage::GameColumns, Step::OtherFocused, Stage::OtherColumns),
    (Stage::GameColumns, Step::FocusLeaves, Stage::NoWindowColumns),
    (Stage::GameColumns, Step::ViewHeld, Stage::TakenBackColumns),
    (Stage::GameColumns, Step::GuideTapped, Stage::Game),
    (Stage::GameColumns, Step::GameEnds, Stage::OtherColumns),
    (Stage::TakenBackColumns, Step::OtherFocused, Stage::OtherColumns),
    (Stage::TakenBackColumns, Step::FocusLeaves, Stage::NoWindowColumns),
    (Stage::TakenBackColumns, Step::ViewHeld, Stage::GameColumns),
    (Stage::TakenBackColumns, Step::GuideTapped, Stage::TakenBack),
    (Stage::TakenBackColumns, Step::PadLost, Stage::GameColumns),
    (Stage::TakenBackColumns, Step::GameEnds, Stage::OtherColumns),
    (Stage::OtherColumns, Step::GameFocused, Stage::GameColumns),
    (Stage::OtherColumns, Step::FocusLeaves, Stage::NoWindowColumns),
    (Stage::OtherColumns, Step::GuideTapped, Stage::OtherWindow),
    (Stage::NoWindowColumns, Step::GameFocused, Stage::GameColumns),
    (Stage::NoWindowColumns, Step::OtherFocused, Stage::OtherColumns),
    (Stage::NoWindowColumns, Step::GuideTapped, Stage::NoWindow),
    (Stage::Menu, Step::GuideTapped, Stage::Game),
    (Stage::Menu, Step::GuideHeld, Stage::Game),
    (Stage::Menu, Step::BackPressed, Stage::Game),
    (Stage::Menu, Step::PadLost, Stage::Game),
    (Stage::CommandList, Step::BackPressed, Stage::Game),
    (Stage::CommandList, Step::GuideTapped, Stage::GameColumns),
    (Stage::CommandList, Step::GuideHeld, Stage::Menu),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Receiver {
    Game,
    Desktop,
    Nobody,
}

impl Stage {
    const fn name(self) -> &'static str {
        match self {
            Self::Game => "game",
            Self::TakenBack => "taken_back",
            Self::FocusGap => "focus_gap",
            Self::OtherWindow => "other_window",
            Self::NoWindow => "no_window",
            Self::GameColumns => "game_columns",
            Self::TakenBackColumns => "taken_back_columns",
            Self::OtherColumns => "other_columns",
            Self::NoWindowColumns => "no_window_columns",
            Self::Menu => "menu",
            Self::CommandList => "command_list",
        }
    }

    const fn receiver(self) -> Receiver {
        match self {
            Self::Game | Self::FocusGap => Receiver::Game,
            Self::TakenBack
            | Self::OtherWindow
            | Self::GameColumns
            | Self::TakenBackColumns
            | Self::OtherColumns => Receiver::Desktop,
            Self::NoWindow | Self::NoWindowColumns | Self::Menu | Self::CommandList => Receiver::Nobody,
        }
    }

    fn forwards(self, step: Step) -> bool {
        matches!(step, Step::ViewHeld | Step::ViewTapped | Step::BackPressed)
            && self.receiver() == Receiver::Game
    }

    const fn hint(self) -> Option<&'static str> {
        match self {
            Self::Game | Self::FocusGap => Some("Pad -> app"),
            Self::TakenBack => Some("Hold View -> app"),
            Self::OtherWindow
            | Self::NoWindow
            | Self::GameColumns
            | Self::TakenBackColumns
            | Self::OtherColumns
            | Self::NoWindowColumns
            | Self::Menu
            | Self::CommandList => None,
        }
    }

    const fn covered(self) -> bool {
        matches!(self, Self::Menu | Self::CommandList)
    }

    const fn possible(self, step: Step) -> bool {
        match step {
            Step::GameFocused | Step::OtherFocused | Step::FocusLeaves | Step::GameEnds => !self.covered(),
            Step::GuideHeld | Step::ListAsked => self.covered() || matches!(self, Self::Game),
            Step::HalfSecondPasses
            | Step::ViewHeld
            | Step::ViewTapped
            | Step::GuideTapped
            | Step::BackPressed
            | Step::PadLost => true,
        }
    }
}

impl Step {
    const fn name(self) -> &'static str {
        match self {
            Self::GameFocused => "game gets focus",
            Self::OtherFocused => "other window gets focus",
            Self::FocusLeaves => "focus leaves every window",
            Self::HalfSecondPasses => "half a second passes",
            Self::ViewHeld => "View held",
            Self::ViewTapped => "View tapped",
            Self::GuideTapped => "Guide tapped",
            Self::GuideHeld => "Guide held",
            Self::ListAsked => "command list asked for",
            Self::BackPressed => "B pressed",
            Self::PadLost => "controller disconnects",
            Self::GameEnds => "game window goes",
        }
    }
}

const GAME: &str = "org.example.Game";
const OTHER: &str = "org.example.Other";
const PAST_DOUBLE_TAP_MILLIS: u64 = 301;
const DOCUMENT: &str = include_str!("../../../../docs/pad-handover.md");

struct Desktop {
    session: Session,
    empty_workspace: bool,
    mirrored: bool,
    keys: usize,
}

impl Desktop {
    fn new() -> Self {
        let mut session = Session::start();
        session.compositor.set_contexts(vec![
            parse_context("app_id = '*'\nbuttons = {}\n[ticker]\nenabled = true\n").unwrap(),
            parse_context(&format!(
                "app_id = '{GAME}'\n[pad]\npassthrough = true\nvirtual = true\n[buttons]\nwest = {{ key = 'r' }}\n"
            ))
            .unwrap(),
            parse_context(&format!(
                "app_id = '{OTHER}'\n[buttons]\nwest = {{ key = 'r' }}\n"
            ))
            .unwrap(),
        ]);
        session.open_window(GAME, "Game", [20, 40, 220, 255]);
        session.open_window(OTHER, "Other", [20, 200, 40, 255]);
        let mut desktop = Self {
            session,
            empty_workspace: false,
            mirrored: false,
            keys: 0,
        };
        desktop.layout(Command::FocusColumnLeft);
        desktop
    }

    fn layout(&mut self, command: Command) {
        self.session.compositor.apply_layout_command(command);
    }

    fn focus_windows(&mut self) {
        if core::mem::take(&mut self.empty_workspace) {
            self.layout(Command::FocusWorkspaceUp);
        }
    }

    fn sync_virtual_pad(&mut self) {
        let mirrored = self.session.compositor.virtual_pad();
        if mirrored && !self.mirrored {
            self.session.compositor.reset_virtual_pad();
        }
        self.mirrored = mirrored;
    }

    fn button(&mut self, name: ButtonName, state: ButtonState) -> bool {
        self.sync_virtual_pad();
        let forwarded = self.mirrored && !self.session.compositor.virtual_pad_button(name, state);
        self.session
            .compositor
            .controller_input(Input::Event(Event::Button { name, state }));
        forwarded
    }

    fn hold(&mut self, name: ButtonName, millis: u64) -> bool {
        let forwarded = self.button(name, ButtonState::Pressed);
        if millis > 0 {
            self.session.advance(millis);
        }
        let _released = self.button(name, ButtonState::Released);
        forwarded
    }

    fn perform(&mut self, step: Step) -> bool {
        match step {
            Step::GameFocused => {
                self.focus_windows();
                self.layout(Command::FocusColumnLeft);
            }
            Step::OtherFocused => {
                self.focus_windows();
                self.layout(Command::FocusColumnRight);
            }
            Step::FocusLeaves => {
                if !core::mem::replace(&mut self.empty_workspace, true) {
                    self.layout(Command::FocusWorkspaceDown);
                }
            }
            Step::HalfSecondPasses => self.session.advance(500),
            Step::ViewHeld => {
                return self.hold(ButtonName::Select, 500);
            }
            Step::ViewTapped => {
                return self.hold(ButtonName::Select, 0);
            }
            Step::GuideTapped => {
                let forwarded = self.hold(ButtonName::Guide, 0);
                self.session.advance(4000);
                return forwarded;
            }
            Step::GuideHeld => {
                return self.hold(ButtonName::Guide, 500);
            }
            Step::ListAsked => self.session.say("what can i say"),
            Step::BackPressed => {
                return self.hold(ButtonName::East, 0);
            }
            Step::PadLost => {
                self.session.compositor.speech_input(SpeechInput::Disconnected);
                self.session.compositor.controller_input(Input::Disconnected);
                self.session.compositor.controller_input(Input::Reconnected);
            }
            Step::GameEnds => self.session.close_window(GAME),
        }
        false
    }

    fn receiver(&mut self) -> Result<Receiver, String> {
        let forwarded = self.hold(ButtonName::West, 0);
        let keys = self.session.client_snapshot().keys_pressed.len();
        let typed = keys != self.keys;
        self.keys = keys;
        match (forwarded, typed) {
            (true, false) => Ok(Receiver::Game),
            (false, true) => Ok(Receiver::Desktop),
            (false, false) => Ok(Receiver::Nobody),
            (true, true) => Err("the game and the desktop both got a button".into()),
        }
    }

    fn hint(&self) -> Option<String> {
        let bar = self.session.compositor.voice_bar();
        let first = bar.ticker()?.entries.first()?.text(|_| true);
        first.ends_with("-> app").then_some(first)
    }

    fn difference(&mut self, stage: Stage) -> Option<String> {
        let receiver = match self.receiver() {
            Ok(receiver) => receiver,
            Err(both) => return Some(both),
        };
        if receiver != stage.receiver() {
            return Some(format!("a button reaches {receiver:?}"));
        }
        let hint = self.hint();
        (!stage.covered() && hint.as_deref() != stage.hint()).then(|| format!("the bar says {hint:?}"))
    }
}

fn play(steps: &[Step]) -> Result<Vec<usize>, String> {
    let mut desktop = Desktop::new();
    let mut rows = Vec::new();
    let mut stage = Stage::Game;
    for (index, step) in steps.iter().copied().enumerate() {
        if !stage.possible(step) {
            continue;
        }
        let forwarded = desktop.perform(step);
        if step == Step::ViewTapped && stage.receiver() != Receiver::Game {
            desktop.session.advance(PAST_DOUBLE_TAP_MILLIS);
        }
        if forwarded != stage.forwards(step) {
            return Err(format!(
                "step {index} {step:?} in {stage:?}: its button reached the game: {forwarded}"
            ));
        }
        if let Some(row) = TABLE
            .iter()
            .position(|(from, cause, _)| (*from, *cause) == (stage, step))
        {
            rows.push(row);
            stage = TABLE[row].2;
        }
        if let Some(difference) = desktop.difference(stage) {
            return Err(format!(
                "step {index} {step:?}: the table says {stage:?}, {difference}"
            ));
        }
        if step == Step::GameEnds {
            break;
        }
    }
    Ok(rows)
}

fn orders(length: core::ops::Range<usize>) -> impl Strategy<Value = Vec<Step>> {
    let step = prop_oneof![
        8 => Just(Step::GameFocused),
        3 => Just(Step::OtherFocused),
        4 => Just(Step::FocusLeaves),
        3 => Just(Step::HalfSecondPasses),
        6 => Just(Step::ViewHeld),
        2 => Just(Step::ViewTapped),
        5 => Just(Step::GuideTapped),
        3 => Just(Step::GuideHeld),
        3 => Just(Step::ListAsked),
        5 => Just(Step::BackPressed),
        3 => Just(Step::PadLost),
        1 => Just(Step::GameEnds),
    ];
    prop::collection::vec(step, length)
}

fn diagram() -> String {
    let mut arrows = String::new();
    for (from, cause, next) in TABLE {
        writeln!(
            arrows,
            "    {} --> {}: {}",
            from.name(),
            next.name(),
            cause.name()
        )
        .unwrap();
    }
    format!("stateDiagram-v2\n    [*] --> game\n{arrows}")
}

#[test]
fn the_pad_follows_its_table() {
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
fn every_row_of_the_pad_table_is_reached() {
    let mut runner = TestRunner::deterministic();
    let mut reached = Vec::new();
    for _ in 0..128 {
        let steps = orders(20..60).new_tree(&mut runner).unwrap().current();
        reached.extend(play(&steps).unwrap());
    }
    let missed: Vec<_> = TABLE
        .iter()
        .enumerate()
        .filter(|(row, _)| !reached.contains(row))
        .collect();
    assert!(missed.is_empty(), "no run reached {missed:?}");
}

#[test]
fn the_pad_diagram_matches_its_table() {
    let expected = diagram();
    let drawn = DOCUMENT
        .split_once("```mermaid\n")
        .and_then(|(_, rest)| rest.split_once("```"))
        .map(|(drawn, _)| drawn.trim_end());
    assert_eq!(
        drawn,
        Some(expected.trim_end()),
        "docs/pad-handover.md needs this diagram:\n{expected}"
    );
}
