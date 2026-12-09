//! The on-screen keyboard's pure step: buttons, the left stick, dictation and time in; draft edits and sends out.

use core::ops::Range;
use core::time::Duration;

use tehuti_protocol::{ButtonName, ButtonState, KeyName};

/// How long a D-pad direction is held before the highlight starts repeating.
pub const REPEAT_DELAY: Duration = Duration::from_millis(300);
/// How long Y stays held before it dictates instead of typing a space.
pub const TALK_HOLD: Duration = Duration::from_millis(300);
/// Keys a second when a held D-pad direction starts repeating.
pub const REPEAT_RATE: u16 = 12;
/// Keys a second a held D-pad direction speeds up to.
pub const REPEAT_MAX_RATE: u16 = 30;
/// How long a direction repeats before it reaches [`REPEAT_MAX_RATE`].
pub const REPEAT_RAMP: Duration = Duration::from_millis(2000);

/// How a held D-pad direction repeats: a delay, then a rate that climbs to a ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Repeat {
    delay: Duration,
    rate: u16,
    max_rate: u16,
    ramp: Duration,
}

impl Default for Repeat {
    fn default() -> Self {
        Self::new(None, None, None, None)
    }
}

impl Repeat {
    /// Configured values over the defaults; a ceiling below the start rate is raised to it.
    #[must_use]
    pub fn new(
        delay_ms: Option<u16>,
        rate: Option<u16>,
        max_rate: Option<u16>,
        ramp_ms: Option<u16>,
    ) -> Self {
        let rate = rate.unwrap_or(REPEAT_RATE).max(1);
        Self {
            delay: delay_ms.map_or(REPEAT_DELAY, |millis| Duration::from_millis(u64::from(millis))),
            rate,
            max_rate: max_rate.unwrap_or(REPEAT_MAX_RATE).max(rate),
            ramp: ramp_ms.map_or(REPEAT_RAMP, |millis| Duration::from_millis(u64::from(millis))),
        }
    }

    /// How long a direction is held before it starts repeating.
    pub(crate) const fn delay(self) -> Duration {
        self.delay
    }

    /// Time to the next move after repeating for `held`: faster the longer the hold.
    pub(crate) fn interval(self, held: Duration) -> Duration {
        let ramp = self.ramp.as_micros().max(1);
        let progress = held.as_micros().min(ramp);
        let climb = u128::from(self.max_rate.saturating_sub(self.rate));
        let rate = u128::from(self.rate)
            .saturating_mul(ramp)
            .saturating_add(climb.saturating_mul(progress));
        // Keys a second scaled by `ramp`: interval = 1 s / (rate / ramp).
        let micros = 1_000_000_u128
            .saturating_mul(ramp)
            .checked_div(rate)
            .unwrap_or(1_000_000)
            .max(1);
        Duration::from_micros(u64::try_from(micros).unwrap_or(u64::MAX))
    }
}
/// Left stick deflection, in thousandths, that picks the next or previous word.
pub const WORD_PICK_DEFLECTION: i16 = 500;
/// The left stick must return inside this deflection before it picks another word.
const WORD_PICK_RELEASE: i16 = 250;
/// Left stick depth, in thousandths, from which a held push keeps picking words.
pub const WORD_REPEAT_FROM: u16 = 800;
/// How long a deep push waits before it keeps picking words.
pub const WORD_REPEAT_DELAY: Duration = Duration::from_millis(350);
/// Words a second at the shallowest repeating push.
pub const WORD_MIN_RATE: u16 = 2;
/// Words a second at a full push.
pub const WORD_MAX_RATE: u16 = 10;

/// How a held left stick keeps picking words: not at all while gentle, faster the deeper the push.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WordRepeat {
    from: u16,
    delay: Duration,
    min_rate: u16,
    max_rate: u16,
}

impl Default for WordRepeat {
    fn default() -> Self {
        Self::new(None, None, None, None)
    }
}

impl WordRepeat {
    /// Configured values over the defaults; a ceiling below the floor is raised to it.
    #[must_use]
    pub fn new(
        from: Option<u16>,
        delay_ms: Option<u16>,
        min_rate: Option<u16>,
        max_rate: Option<u16>,
    ) -> Self {
        let min_rate = min_rate.unwrap_or(WORD_MIN_RATE).max(1);
        Self {
            from: from
                .unwrap_or(WORD_REPEAT_FROM)
                .clamp(WORD_PICK_DEFLECTION.unsigned_abs(), 1000),
            delay: delay_ms.map_or(WORD_REPEAT_DELAY, |millis| {
                Duration::from_millis(u64::from(millis))
            }),
            min_rate,
            max_rate: max_rate.unwrap_or(WORD_MAX_RATE).max(min_rate),
        }
    }

    /// Time between picks at a push `depth` thousandths deep.
    fn interval(self, depth: u16) -> Duration {
        let span = u32::from(1000_u16.saturating_sub(self.from)).max(1);
        let into = u32::from(depth.clamp(self.from, 1000).saturating_sub(self.from));
        let climb = u32::from(self.max_rate.saturating_sub(self.min_rate));
        // Words a second times `span`, so the integer maths keeps its precision.
        let scaled = u64::from(self.min_rate)
            .saturating_mul(u64::from(span))
            .saturating_add(u64::from(climb).saturating_mul(u64::from(into)));
        let micros = 1_000_000_u64
            .saturating_mul(u64::from(span))
            .checked_div(scaled)
            .unwrap_or(1_000_000)
            .max(1);
        Duration::from_micros(micros)
    }
}

/// A left stick held deep enough to keep picking words: which way, how deep, time to the next pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeldStick {
    forward: bool,
    depth: u16,
    remaining: Duration,
}

/// Every row spans this many width units.
pub const ROW_UNITS: u8 = 28;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Text(&'static str),
    /// Terminal strip key: taps the key with any latched modifiers, keeping the draft.
    Tap(KeyName),
    /// One-shot modifier: latches until the next key.
    Modifier(Modifier),
    Shift,
    Symbols,
    Backspace,
    Send,
    CaretLeft,
    CaretRight,
    Space,
}

/// One key and its width in [`ROW_UNITS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub key: Key,
    pub width: u8,
}

const fn slot(key: Key, width: u8) -> Slot {
    Slot { key, width }
}

const fn letter(character: char) -> Slot {
    slot(Key::Char(character), 2)
}

pub type Rows = [&'static [Slot]; 3];

const LETTERS: Rows = [
    &[
        slot(Key::Shift, 4),
        letter('q'),
        letter('w'),
        letter('e'),
        letter('r'),
        letter('t'),
        letter('y'),
        letter('u'),
        letter('i'),
        letter('o'),
        letter('p'),
        slot(Key::Backspace, 4),
    ],
    &[
        slot(Key::Symbols, 4),
        letter('a'),
        letter('s'),
        letter('d'),
        letter('f'),
        letter('g'),
        letter('h'),
        letter('j'),
        letter('k'),
        letter('l'),
        letter('\''),
        slot(Key::Send, 4),
    ],
    &[
        slot(Key::CaretLeft, 4),
        letter('z'),
        letter('x'),
        letter('c'),
        letter('v'),
        letter('b'),
        letter('n'),
        letter('m'),
        letter(','),
        letter('.'),
        slot(Key::Space, 4),
        slot(Key::CaretRight, 2),
    ],
];

const SYMBOLS: Rows = [
    &[
        slot(Key::Shift, 4),
        letter('1'),
        letter('2'),
        letter('3'),
        letter('4'),
        letter('5'),
        letter('6'),
        letter('7'),
        letter('8'),
        letter('9'),
        letter('0'),
        slot(Key::Backspace, 4),
    ],
    &[
        slot(Key::Symbols, 4),
        letter('@'),
        letter('#'),
        letter('$'),
        letter('%'),
        letter('&'),
        letter('-'),
        letter('+'),
        letter('('),
        letter(')'),
        letter('"'),
        slot(Key::Send, 4),
    ],
    &[
        slot(Key::CaretLeft, 4),
        letter('!'),
        letter('?'),
        letter(':'),
        letter(';'),
        letter('/'),
        letter('*'),
        letter('='),
        letter('_'),
        letter('~'),
        slot(Key::Space, 4),
        slot(Key::CaretRight, 2),
    ],
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FieldKind {
    #[default]
    Normal,
    Multiline,
    Url,
    Email,
    Password,
    Terminal,
}

const fn tap(key: KeyName) -> Slot {
    slot(Key::Tap(key), 2)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Control,
    Alt,
}

/// The terminal strip above the letters, Termux style.
const STRIP: &[Slot] = &[
    tap(KeyName::Escape),
    tap(KeyName::Tab),
    slot(Key::Modifier(Modifier::Control), 2),
    slot(Key::Modifier(Modifier::Alt), 2),
    tap(KeyName::Left),
    tap(KeyName::Up),
    tap(KeyName::Down),
    tap(KeyName::Right),
    tap(KeyName::PageUp),
    tap(KeyName::PageDown),
    letter('/'),
    letter('-'),
    slot(Key::Char('|'), 4),
];

const TERMINAL_LETTERS: [&[Slot]; 5] = [
    STRIP,
    LETTERS[0],
    LETTERS[1],
    LETTERS[2],
    &[
        letter('|'),
        letter('&'),
        letter('>'),
        letter('<'),
        letter(';'),
        letter('$'),
        letter('~'),
        letter('`'),
        letter('-'),
        letter('_'),
        letter('/'),
        letter('*'),
        slot(Key::Space, 4),
    ],
];

/// Symbols with the pipe, redirections and backtick a shell needs.
const SHELL_SYMBOLS: [&[Slot]; 4] = [
    STRIP,
    SYMBOLS[0],
    &[
        slot(Key::Symbols, 4),
        letter('#'),
        letter('$'),
        letter('|'),
        letter('&'),
        letter('<'),
        letter('>'),
        letter('@'),
        letter('('),
        letter(')'),
        letter('"'),
        slot(Key::Send, 4),
    ],
    &[
        slot(Key::CaretLeft, 4),
        letter('!'),
        letter('?'),
        letter(':'),
        letter(';'),
        letter('`'),
        letter('*'),
        letter('='),
        letter('_'),
        letter('~'),
        slot(Key::Space, 4),
        slot(Key::CaretRight, 2),
    ],
];

/// A key tap with modifiers, for terminals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChordKey {
    Named(KeyName),
    Char(char),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub control: bool,
    pub alt: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub key: ChordKey,
    pub modifiers: Modifiers,
}

impl Chord {
    /// Ctrl-C, which interrupts a terminal's foreground program.
    pub const INTERRUPT: Self = Self {
        key: ChordKey::Char('c'),
        modifiers: Modifiers {
            control: true,
            alt: false,
        },
    };
}

const URL: Rows = [
    LETTERS[0],
    LETTERS[1],
    &[
        slot(Key::CaretLeft, 4),
        letter('z'),
        letter('x'),
        letter('c'),
        letter('v'),
        letter('b'),
        letter('n'),
        letter('m'),
        letter('/'),
        slot(Key::Text(".com"), 4),
        slot(Key::CaretRight, 4),
    ],
];
const EMAIL: Rows = [
    LETTERS[0],
    LETTERS[1],
    &[
        slot(Key::CaretLeft, 4),
        letter('z'),
        letter('x'),
        letter('c'),
        letter('v'),
        letter('b'),
        letter('n'),
        letter('m'),
        letter('@'),
        letter('.'),
        slot(Key::Space, 4),
        slot(Key::CaretRight, 2),
    ],
];

/// What the caller does with a button after the keyboard has seen it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    /// The keyboard ignores the button; route it as usual.
    Pass,
    Consumed,
    /// Deliver this draft to the focused application.
    Send(String),
    /// Deliver this draft, which may be empty, then tap the chord.
    Chord(String, Chord),
    /// Y was released after a hold that started dictation; stop capturing.
    StopTalking,
}

/// Y on the open keyboard: a tap types a space, a hold dictates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpaceHold {
    Waiting(Duration),
    Talking,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    #[expect(
        clippy::min_ident_chars,
        reason = "Up matches the other D-pad direction names"
    )]
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    const fn from_button(name: ButtonName) -> Option<Self> {
        match name {
            ButtonName::DpadUp => Some(Self::Up),
            ButtonName::DpadDown => Some(Self::Down),
            ButtonName::DpadLeft => Some(Self::Left),
            ButtonName::DpadRight => Some(Self::Right),
            ButtonName::South
            | ButtonName::East
            | ButtonName::North
            | ButtonName::West
            | ButtonName::LeftBumper
            | ButtonName::RightBumper
            | ButtonName::LeftTrigger
            | ButtonName::RightTrigger
            | ButtonName::Select
            | ButtonName::Record
            | ButtonName::Start
            | ButtonName::Guide
            | ButtonName::LeftStick
            | ButtonName::RightStick
            | ButtonName::Paddle1
            | ButtonName::Paddle2
            | ButtonName::Paddle3
            | ButtonName::Paddle4 => None,
        }
    }
}

/// Whether the focused app is a terminal, from its field or its context.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum AppKind {
    #[default]
    Other,
    Terminal,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Layer {
    #[default]
    Letters,
    Capitals,
    Symbols {
        capitals: bool,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum DraftRetention {
    #[default]
    Discard,
    Keep,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum DraftMode {
    #[default]
    Draft,
    Synced {
        anchor: usize,
    },
}

/// One live replacement, with byte counts outside the application's selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub before: usize,
    pub after: usize,
    pub text: String,
    pub caret: usize,
}

/// A held D-pad direction: time to its next move, and how long it has repeated (`None` while waiting).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeldDirection {
    direction: Direction,
    remaining: Duration,
    repeating: Option<Duration>,
}

/// Anonymous activity from one opening of the on-screen keyboard.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionSummary {
    pub inputs: std::collections::BTreeMap<String, u64>,
    pub character_edits: u64,
    pub word_edits: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keyboard {
    pad_family: crate::pad::PadFamily,
    session: Option<SessionSummary>,
    summaries: Vec<SessionSummary>,
    edits: Vec<Edit>,
    mode: DraftMode,
    field_kind: FieldKind,
    dictation: crate::DictationMode,
    app: AppKind,
    latched: Modifiers,
    revealed: Option<(Range<usize>, Duration)>,
    layer: Layer,
    highlight: (usize, usize),
    draft: String,
    draft_retention: DraftRetention,
    caret: usize,
    word: Option<Range<usize>>,
    captured: Vec<ButtonName>,
    repeat: Option<HeldDirection>,
    repeat_speed: Repeat,
    stick_engaged: bool,
    word_repeat: WordRepeat,
    held_stick: Option<HeldStick>,
    send_on_start_release: bool,
    space: Option<SpaceHold>,
    start: Option<SpaceHold>,
}

impl Keyboard {
    pub const fn set_pad_family(&mut self, family: crate::pad::PadFamily) {
        self.pad_family = family;
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.session.is_some()
    }

    /// Opens with the highlight on the first letter.
    pub fn open(&mut self) {
        if self.is_open() {
            return;
        }
        *self = Self {
            session: Some(SessionSummary::default()),
            summaries: core::mem::take(&mut self.summaries),
            pad_family: self.pad_family,
            mode: self.mode.clone(),
            word: self.word.clone(),
            field_kind: self.field_kind,
            dictation: self.dictation,
            app: self.app,
            draft: if self.synced() || self.draft_retention == DraftRetention::Keep {
                core::mem::take(&mut self.draft)
            } else {
                String::new()
            },
            caret: if self.synced() || self.draft_retention == DraftRetention::Keep {
                self.caret
            } else {
                0
            },
            draft_retention: self.draft_retention,
            highlight: (usize::from(self.rows().len() > LETTERS.len()), 1),
            captured: core::mem::take(&mut self.captured),
            stick_engaged: self.stick_engaged,
            word_repeat: self.word_repeat,
            repeat_speed: self.repeat_speed,
            ..Self::default()
        };
    }

    /// Closes, keeping the draft only when configured; consumed releases stay consumed.
    pub fn close(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        self.summaries.push(session);
        self.revealed = None;
        if !self.synced() && self.draft_retention == DraftRetention::Discard {
            self.draft.clear();
            self.caret = 0;
        }
        self.word = None;
        self.repeat = None;
        self.held_stick = None;
        self.layer = Layer::Letters;
        self.latched = Modifiers::default();
    }

    /// Sets how a held left stick keeps picking words; a push in progress keeps its pace.
    pub const fn set_word_repeat(&mut self, repeat: WordRepeat) {
        self.word_repeat = repeat;
    }

    /// Sets how a held D-pad direction repeats; a hold in progress keeps its pace.
    pub const fn set_repeat(&mut self, repeat: Repeat) {
        self.repeat_speed = repeat;
    }

    /// Chooses whether closing keeps the local draft.
    pub const fn set_keep_draft(&mut self, keep: bool) {
        self.draft_retention = if keep {
            DraftRetention::Keep
        } else {
            DraftRetention::Discard
        };
    }

    /// Whether a press of `name` was consumed and its release is still due.
    #[must_use]
    pub fn holds(&self, name: ButtonName) -> bool {
        self.captured.contains(&name)
    }

    /// Makes the held Menu dictate at the hold threshold instead of sending.
    pub const fn arm_start_dictation(&mut self) {
        if self.send_on_start_release && self.start.is_none() {
            self.start = Some(SpaceHold::Waiting(Duration::ZERO));
        }
    }

    /// Whether a keyboard button hold is dictating.
    #[must_use]
    pub fn talking(&self) -> bool {
        self.space == Some(SpaceHold::Talking) || self.start == Some(SpaceHold::Talking)
    }

    /// Keeps the held Start from sending, because it became part of the escape chord.
    pub const fn cancel_send(&mut self) {
        self.send_on_start_release = false;
        if matches!(self.start, Some(SpaceHold::Waiting(_))) {
            self.start = None;
        }
    }

    /// Forgets held buttons, for a disconnected controller.
    pub fn release_all(&mut self) {
        self.captured.clear();
        self.send_on_start_release = false;
        self.space = None;
        self.start = None;
        self.repeat = None;
        self.stick_engaged = false;
    }

    #[must_use]
    pub fn draft(&self) -> &str {
        &self.draft
    }

    /// Mirrors validated application text, excluding password fields.
    pub fn set_surrounding(&mut self, surrounding: Option<(String, usize, usize)>) {
        let surrounding = surrounding.filter(|(text, cursor, anchor)| {
            !self.password_field_active()
                && text.len() <= 4000
                && text.is_char_boundary(*cursor)
                && text.is_char_boundary(*anchor)
        });
        if let Some((text, cursor, anchor)) = surrounding {
            self.draft = text;
            self.caret = cursor;
            self.word = (cursor != anchor).then_some(cursor.min(anchor)..cursor.max(anchor));
            self.mode = DraftMode::Synced { anchor };
            self.revealed = None;
        } else if self.synced() {
            self.mode = DraftMode::Draft;
            self.draft.clear();
            self.caret = 0;
            self.word = None;
        }
    }

    #[must_use]
    pub const fn synced(&self) -> bool {
        matches!(self.mode, DraftMode::Synced { .. })
    }

    /// Application selection anchor, before the next live edit.
    #[must_use]
    pub const fn application_anchor(&self) -> Option<usize> {
        match self.mode {
            DraftMode::Draft => None,
            DraftMode::Synced { anchor } => Some(anchor),
        }
    }

    /// Drains live replacements in the order they were made.
    pub fn take_edits(&mut self) -> Vec<Edit> {
        core::mem::take(&mut self.edits)
    }

    /// Character edits and picked-word edits in the current session.
    #[must_use]
    pub const fn edit_counts(&self) -> (u64, u64) {
        match &self.session {
            Some(session) => (session.character_edits, session.word_edits),
            None => (0, 0),
        }
    }

    /// Drains summaries produced by closing keyboard sessions.
    pub fn take_summaries(&mut self) -> Vec<SessionSummary> {
        core::mem::take(&mut self.summaries)
    }

    pub(crate) fn record_input(&mut self) {
        let layer = if self.symbols() {
            "symbols"
        } else if self.shifted() {
            "capitals"
        } else {
            "letters"
        };
        if let Some(session) = &mut self.session {
            let count = session.inputs.entry(layer.into()).or_default();
            *count = count.saturating_add(1);
        }
    }

    fn record_edit(&mut self, range: Range<usize>, text: &str) {
        if let Some(session) = &mut self.session {
            if self.word.is_some() {
                session.word_edits = session.word_edits.saturating_add(1);
            } else {
                session.character_edits = session.character_edits.saturating_add(1);
            }
        }
        if let Some(anchor) = self.application_anchor() {
            let start = self.caret.min(anchor);
            let end = self.caret.max(anchor);
            let caret = range.start.saturating_add(text.len());
            self.edits.push(Edit {
                before: start.saturating_sub(range.start),
                after: range.end.saturating_sub(end),
                text: text.into(),
                caret,
            });
            self.mode = DraftMode::Synced { anchor: caret };
        }
    }

    /// Records that a live edit collapsed the application's selection.
    pub const fn edit_applied(&mut self) {
        if self.synced() {
            self.mode = DraftMode::Synced { anchor: self.caret };
        }
    }

    #[must_use]
    pub const fn mode_label(&self) -> &'static str {
        if self.synced() {
            "synced"
        } else {
            "draft · not synced"
        }
    }

    /// Updates the committed field purpose; a different field discards the draft.
    pub fn set_field_kind(&mut self, kind: FieldKind, changed: bool) {
        if changed || self.field_kind != kind {
            self.mode = DraftMode::Draft;
            self.draft.clear();
            self.caret = 0;
            self.word = None;
            self.revealed = None;
        }
        self.field_kind = kind;
        self.clamp_highlight();
    }

    #[must_use]
    pub const fn field_kind(&self) -> FieldKind {
        self.field_kind
    }

    /// Marks whether the focused field is a single-line non-terminal input.
    pub const fn set_single_line_field(&mut self, single_line: bool) {
        self.dictation = if single_line {
            crate::DictationMode::SingleLine
        } else {
            crate::DictationMode::Sentence
        };
    }

    /// Marks the focused app a terminal, which picks the terminal layout and B behaviour.
    pub fn set_terminal(&mut self, terminal: bool) {
        self.app = if terminal {
            AppKind::Terminal
        } else {
            AppKind::Other
        };
        self.clamp_highlight();
    }

    #[must_use]
    pub const fn terminal(&self) -> bool {
        matches!(self.app, AppKind::Terminal)
    }

    /// True while the focused text field has password purpose, even with the overlay closed.
    #[must_use]
    pub fn password_field_active(&self) -> bool {
        self.field_kind == FieldKind::Password
    }

    /// Draft text safe to display, with one mask character per hidden character.
    #[must_use]
    pub fn displayed_draft(&self) -> String {
        if !self.password_field_active() {
            return self.draft.clone();
        }
        self.draft
            .char_indices()
            .map(|(index, character)| {
                if self
                    .revealed
                    .as_ref()
                    .is_some_and(|(range, _)| range.contains(&index))
                {
                    character
                } else {
                    '*'
                }
            })
            .collect()
    }

    /// Byte offset of the caret in the draft.
    #[must_use]
    pub const fn caret(&self) -> usize {
        self.caret
    }

    /// The word the left stick picked, as a byte range of the draft.
    #[must_use]
    pub fn picked_word(&self) -> Option<Range<usize>> {
        self.word.clone()
    }

    /// The highlighted key as (row, index in row).
    #[must_use]
    pub const fn highlight(&self) -> (usize, usize) {
        self.highlight
    }

    #[must_use]
    pub const fn shifted(&self) -> bool {
        matches!(self.layer, Layer::Capitals)
    }

    #[must_use]
    pub const fn symbols(&self) -> bool {
        matches!(self.layer, Layer::Symbols { .. })
    }

    /// The keys of the current layer, top row first.
    #[must_use]
    pub const fn rows(&self) -> &'static [&'static [Slot]] {
        match (self.terminal(), self.symbols()) {
            (true, true) => &SHELL_SYMBOLS,
            (true, false) => &TERMINAL_LETTERS,
            (false, true) => &SYMBOLS,
            (false, false) => match self.field_kind {
                FieldKind::Url => &URL,
                FieldKind::Email => &EMAIL,
                FieldKind::Terminal => &TERMINAL_LETTERS,
                FieldKind::Normal | FieldKind::Multiline | FieldKind::Password => &LETTERS,
            },
        }
    }

    /// Modifiers a strip tap latched for the next key.
    #[must_use]
    pub const fn latched(&self) -> Modifiers {
        self.latched
    }

    #[must_use]
    pub const fn is_latched(&self, modifier: Modifier) -> bool {
        match modifier {
            Modifier::Control => self.latched.control,
            Modifier::Alt => self.latched.alt,
        }
    }

    #[must_use]
    pub fn highlighted_key(&self) -> Option<Key> {
        let (row, index) = self.highlight;
        self.rows()
            .get(row)
            .and_then(|keys| keys.get(index))
            .map(|slot| slot.key)
    }

    /// Offers one button. `shoulders_move_caret` is false when LB and RB drive columns.
    pub fn button(&mut self, name: ButtonName, state: ButtonState, shoulders_move_caret: bool) -> Response {
        if name == ButtonName::Guide {
            self.cancel_send();
        }
        if state == ButtonState::Released {
            if name == ButtonName::Start && self.start.take() == Some(SpaceHold::Talking) {
                self.captured.retain(|held| *held != name);
                return Response::StopTalking;
            }
            if name == ButtonName::Start && core::mem::take(&mut self.send_on_start_release) {
                self.captured.retain(|held| *held != name);
                return self.chord(ChordKey::Named(KeyName::Enter));
            }
            let Some(index) = self.captured.iter().position(|held| *held == name) else {
                return Response::Pass;
            };
            let _released = self.captured.remove(index);
            if name == ButtonName::North {
                return self.release_space();
            }
            if self
                .repeat
                .is_some_and(|_| Direction::from_button(name).is_some())
            {
                self.repeat = None;
            }
            return Response::Consumed;
        }
        if self.captured.contains(&name) {
            return Response::Consumed;
        }
        if !self.is_open() || !captures(name, shoulders_move_caret) {
            return Response::Pass;
        }
        self.captured.push(name);
        self.press(name)
    }

    fn press(&mut self, name: ButtonName) -> Response {
        if let Some(direction) = Direction::from_button(name) {
            self.move_highlight(direction);
            self.repeat = Some(HeldDirection {
                direction,
                remaining: self.repeat_speed.delay,
                repeating: None,
            });
            return Response::Consumed;
        }
        if name == self.pad_family.button(crate::pad::Role::Confirm) {
            return self.activate();
        }
        if name == self.pad_family.button(crate::pad::Role::Back) {
            self.close();
            return Response::Consumed;
        }
        self.edit_button(name);
        Response::Consumed
    }

    fn edit_button(&mut self, name: ButtonName) {
        match name {
            ButtonName::West => self.backspace(),
            ButtonName::North => self.space = Some(SpaceHold::Waiting(Duration::ZERO)),
            ButtonName::Start => {
                self.send_on_start_release = true;
            }
            ButtonName::LeftBumper => self.move_caret(false),
            ButtonName::RightBumper => self.move_caret(true),
            ButtonName::LeftStick => self.toggle_symbols(),
            ButtonName::South
            | ButtonName::East
            | ButtonName::RightStick
            | ButtonName::Paddle1
            | ButtonName::Paddle2
            | ButtonName::Paddle3
            | ButtonName::Paddle4
            | ButtonName::LeftTrigger
            | ButtonName::RightTrigger
            | ButtonName::Select
            | ButtonName::Record
            | ButtonName::Guide
            | ButtonName::DpadUp
            | ButtonName::DpadDown
            | ButtonName::DpadLeft
            | ButtonName::DpadRight => {}
        }
    }

    fn activate(&mut self) -> Response {
        match self.highlighted_key() {
            Some(Key::Char(character)) => self.activate_character(character),
            Some(Key::Tap(key)) => self.chord(ChordKey::Named(key)),
            Some(Key::Send) => self.send(),
            Some(Key::Modifier(modifier)) => {
                self.toggle_modifier(modifier);
                Response::Consumed
            }
            Some(Key::Shift) => {
                self.toggle_shift();
                Response::Consumed
            }
            Some(Key::Symbols) => {
                self.toggle_symbols();
                Response::Consumed
            }
            Some(key) => {
                self.activate_edit_key(key);
                Response::Consumed
            }
            None => Response::Consumed,
        }
    }

    fn activate_character(&mut self, character: char) -> Response {
        if self.latched != Modifiers::default() {
            return self.chord(ChordKey::Char(character));
        }
        let character = if self.shifted() {
            character.to_uppercase().next().unwrap_or(character)
        } else {
            character
        };
        self.type_text(character.encode_utf8(&mut [0; 4]));
        Response::Consumed
    }

    const fn toggle_modifier(&mut self, modifier: Modifier) {
        match modifier {
            Modifier::Control => self.latched.control = !self.latched.control,
            Modifier::Alt => self.latched.alt = !self.latched.alt,
        }
    }

    const fn toggle_shift(&mut self) {
        self.layer = if self.shifted() {
            Layer::Letters
        } else {
            Layer::Capitals
        };
    }

    fn activate_edit_key(&mut self, key: Key) {
        match key {
            Key::Text(text) => self.type_text(text),
            Key::Backspace => self.backspace(),
            Key::CaretLeft => self.move_caret(false),
            Key::CaretRight => self.move_caret(true),
            Key::Space => self.type_text(" "),
            Key::Char(_) | Key::Tap(_) | Key::Modifier(_) | Key::Shift | Key::Symbols | Key::Send => {}
        }
    }

    /// Sends Enter with the draft, or another chord immediately, and releases modifiers.
    fn chord(&mut self, key: ChordKey) -> Response {
        let draft = if key == ChordKey::Named(KeyName::Enter) && !self.synced() {
            self.caret = 0;
            self.word = None;
            self.revealed = None;
            core::mem::take(&mut self.draft)
        } else {
            String::new()
        };
        let modifiers = core::mem::take(&mut self.latched);
        Response::Chord(draft, Chord { key, modifiers })
    }

    fn toggle_symbols(&mut self) {
        self.layer = match self.layer {
            Layer::Letters => Layer::Symbols { capitals: false },
            Layer::Capitals => Layer::Symbols { capitals: true },
            Layer::Symbols { capitals: false } => Layer::Letters,
            Layer::Symbols { capitals: true } => Layer::Capitals,
        };
        self.clamp_highlight();
    }

    /// Sends the draft and keeps the keyboard open; terminals also tap Enter.
    fn send(&mut self) -> Response {
        if self.synced() || self.terminal() {
            return self.chord(ChordKey::Named(KeyName::Enter));
        }
        let draft = core::mem::take(&mut self.draft);
        self.caret = 0;
        self.word = None;
        if draft.is_empty() {
            Response::Consumed
        } else {
            Response::Send(draft)
        }
    }

    fn release_space(&mut self) -> Response {
        match self.space.take() {
            Some(SpaceHold::Talking) => Response::StopTalking,
            Some(SpaceHold::Waiting(_)) if self.is_open() => {
                self.type_text(" ");
                Response::Consumed
            }
            Some(SpaceHold::Waiting(_)) | None => Response::Consumed,
        }
    }

    /// Advances D-pad hold-repeat and button holds; true when a hold starts dictation.
    pub fn tick(&mut self, elapsed: Duration) -> bool {
        let talk = self.tick_space(elapsed) | self.tick_start(elapsed);
        self.tick_reveal_and_repeat(elapsed);
        self.tick_stick(elapsed);
        talk
    }

    fn tick_start(&mut self, elapsed: Duration) -> bool {
        let Some(SpaceHold::Waiting(held)) = &mut self.start else {
            return false;
        };
        *held = held.saturating_add(elapsed);
        if *held < TALK_HOLD || self.session.is_none() || self.password_field_active() {
            return false;
        }
        self.start = Some(SpaceHold::Talking);
        self.send_on_start_release = false;
        true
    }

    fn tick_space(&mut self, elapsed: Duration) -> bool {
        let Some(SpaceHold::Waiting(held)) = &mut self.space else {
            return false;
        };
        *held = held.saturating_add(elapsed);
        if *held < TALK_HOLD || self.session.is_none() || self.password_field_active() {
            return false;
        }
        self.space = Some(SpaceHold::Talking);
        true
    }

    fn tick_reveal_and_repeat(&mut self, elapsed: Duration) {
        if let Some((_, remaining)) = &mut self.revealed {
            *remaining = remaining.saturating_sub(elapsed);
            if remaining.is_zero() {
                self.revealed = None;
            }
        }
        let Some(mut held) = self.repeat else {
            return;
        };
        let mut elapsed = elapsed.min(Duration::from_secs(1));
        let mut repeating = held.repeating.unwrap_or_default();
        while elapsed >= held.remaining {
            self.move_highlight(held.direction);
            elapsed = elapsed.saturating_sub(held.remaining);
            repeating = repeating.saturating_add(if held.repeating.is_some() {
                held.remaining
            } else {
                Duration::ZERO
            });
            held.repeating = Some(repeating);
            held.remaining = self.repeat_speed.interval(repeating);
        }
        if let Some(clock) = &mut held.repeating {
            *clock = clock.saturating_add(elapsed);
        }
        held.remaining = held.remaining.saturating_sub(elapsed);
        self.repeat = Some(held);
    }

    /// A left-stick flick picks a word horizontally or moves the caret one line vertically.
    pub fn left_stick(&mut self, x: i16, y: i16) {
        let deflection = x.unsigned_abs().max(y.unsigned_abs());
        if deflection < WORD_PICK_RELEASE.unsigned_abs() {
            self.stick_engaged = false;
            self.held_stick = None;
            return;
        }
        let horizontal = x.unsigned_abs() >= y.unsigned_abs();
        if self.stick_engaged {
            self.hold_stick(x, horizontal, deflection);
            return;
        }
        if deflection < WORD_PICK_DEFLECTION.unsigned_abs() {
            return;
        }
        self.stick_engaged = true;
        self.hold_stick(x, horizontal, deflection);
        if self.is_open() {
            if x.unsigned_abs() >= y.unsigned_abs() {
                self.pick_word(x > 0);
            } else {
                self.move_line(y > 0);
            }
        }
    }

    /// Follows a deep horizontal push so a held stick keeps picking; anything else stops it.
    const fn hold_stick(&mut self, x: i16, horizontal: bool, deflection: u16) {
        if !horizontal || deflection < self.word_repeat.from {
            self.held_stick = None;
            return;
        }
        let forward = x > 0;
        let remaining = match self.held_stick {
            Some(held) if held.forward == forward => held.remaining,
            _ => self.word_repeat.delay,
        };
        self.held_stick = Some(HeldStick {
            forward,
            depth: deflection,
            remaining,
        });
    }

    fn tick_stick(&mut self, elapsed: Duration) {
        let Some(mut held) = self.held_stick else {
            return;
        };
        if !self.is_open() {
            return;
        }
        let mut elapsed = elapsed.min(Duration::from_secs(1));
        while elapsed >= held.remaining {
            self.pick_word(held.forward);
            elapsed = elapsed.saturating_sub(held.remaining);
            held.remaining = self.word_repeat.interval(held.depth);
        }
        held.remaining = held.remaining.saturating_sub(elapsed);
        self.held_stick = Some(held);
    }

    fn move_line(&mut self, down: bool) {
        let Some((prefix, suffix)) = self.draft.split_at_checked(self.caret) else {
            return;
        };
        let start = prefix.rfind('\n').map_or(0, |index| index.saturating_add(1));
        let column = prefix.rsplit('\n').next().unwrap_or_default().chars().count();
        let target = if down {
            let Some(end) = suffix.find('\n') else {
                return;
            };
            self.caret.saturating_add(end).saturating_add(1)
        } else {
            let Some(end) = start.checked_sub(1) else {
                return;
            };
            prefix
                .get(..end)
                .and_then(|lines| lines.rfind('\n'))
                .map_or(0, |index| index.saturating_add(1))
        };
        let Some(remaining) = self.draft.get(target..) else {
            return;
        };
        let line = remaining.split('\n').next().unwrap_or_default();
        let offset = line
            .char_indices()
            .nth(column)
            .map_or(line.len(), |(index, _)| index);
        self.caret = target.saturating_add(offset);
        self.word = None;
    }

    /// Inserts dictated text at the caret, or over the picked word, keeping words apart.
    pub fn dictate(&mut self, text: &str) {
        if self.password_field_active() {
            return;
        }
        let text = if self.dictation == crate::DictationMode::SingleLine {
            crate::trim_single_line_dictation(text)
        } else {
            text.trim()
        };
        if text.is_empty() {
            return;
        }
        let start = self.word.as_ref().map_or(self.caret, |word| word.start);
        let joined = if self
            .draft
            .get(..start)
            .and_then(|prefix| prefix.chars().next_back())
            .is_some_and(|previous| !previous.is_whitespace())
        {
            format!(" {text}")
        } else {
            text.to_owned()
        };
        self.type_text(&joined);
    }

    fn type_text(&mut self, text: &str) {
        let range = self.word.clone().unwrap_or(self.caret..self.caret);
        self.record_edit(range, text);
        if let Some(word) = self.word.take() {
            self.draft.replace_range(word.clone(), "");
            self.caret = word.start;
        }
        self.draft.insert_str(self.caret, text);
        self.caret = self.caret.saturating_add(text.len());
        self.revealed = text.char_indices().next_back().map(|(index, _)| {
            (
                self.caret.saturating_sub(text.len()).saturating_add(index)..self.caret,
                Duration::from_millis(1500),
            )
        });
    }

    fn backspace(&mut self) {
        self.revealed = None;
        if let Some(word) = self.word.clone() {
            self.record_edit(word.clone(), "");
            self.word = None;
            self.draft.replace_range(word.clone(), "");
            self.caret = word.start;
            return;
        }
        if let Some(previous) = self.previous_boundary() {
            self.record_edit(previous..self.caret, "");
            self.draft.replace_range(previous..self.caret, "");
            self.caret = previous;
        }
    }

    fn previous_boundary(&self) -> Option<usize> {
        self.draft
            .get(..self.caret)
            .and_then(|prefix| prefix.char_indices().next_back())
            .map(|(index, _)| index)
    }

    fn move_caret(&mut self, right: bool) {
        if let Some(word) = self.word.take() {
            self.caret = if right { word.end } else { word.start };
            return;
        }
        self.caret = if right {
            self.draft
                .get(self.caret..)
                .and_then(|suffix| suffix.chars().next())
                .map_or(self.caret, |next| self.caret.saturating_add(next.len_utf8()))
        } else {
            self.previous_boundary().unwrap_or(0)
        };
    }

    fn words(&self) -> Vec<Range<usize>> {
        let mut words = Vec::new();
        let mut start = None;
        for (index, character) in self.draft.char_indices() {
            match (character.is_whitespace(), start) {
                (false, None) => start = Some(index),
                (true, Some(begin)) => {
                    words.push(begin..index);
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(begin) = start {
            words.push(begin..self.draft.len());
        }
        words
    }

    fn pick_word(&mut self, next: bool) {
        let words = self.words();
        let picked = match (&self.word, next) {
            (Some(current), true) => words.into_iter().find(|word| word.start >= current.end),
            (Some(current), false) => words.into_iter().rev().find(|word| word.end <= current.start),
            (None, true) => words.into_iter().find(|word| word.end > self.caret),
            (None, false) => words.into_iter().rev().find(|word| word.start < self.caret),
        };
        if let Some(word) = picked {
            self.caret = word.end;
            self.word = Some(word);
        }
    }

    fn move_highlight(&mut self, direction: Direction) {
        let rows = self.rows();
        let (row, index) = self.highlight;
        let Some(current) = rows.get(row) else {
            self.highlight = (0, 0);
            return;
        };
        self.highlight = match direction {
            Direction::Left => (
                row,
                index
                    .checked_sub(1)
                    .unwrap_or_else(|| current.len().saturating_sub(1)),
            ),
            Direction::Right => (
                row,
                index.saturating_add(1).checked_rem(current.len()).unwrap_or(0),
            ),
            Direction::Up | Direction::Down => {
                let target = if direction == Direction::Up {
                    row.checked_sub(1).unwrap_or_else(|| rows.len().saturating_sub(1))
                } else {
                    row.saturating_add(1).checked_rem(rows.len()).unwrap_or(0)
                };
                let centre = centre(current, index);
                (target, rows.get(target).map_or(0, |keys| key_at(keys, centre)))
            }
        };
    }

    fn clamp_highlight(&mut self) {
        let row = self.highlight.0.min(self.rows().len().saturating_sub(1));
        let index = self.highlight.1;
        let length = self.rows().get(row).map_or(0, |keys| keys.len());
        self.highlight = (row, index.min(length.saturating_sub(1)));
    }
}

/// The buttons the open keyboard keeps from the rest of routing.
const fn captures(name: ButtonName, shoulders_move_caret: bool) -> bool {
    match name {
        ButtonName::Guide | ButtonName::Record | ButtonName::Select => false,
        ButtonName::LeftBumper | ButtonName::RightBumper => shoulders_move_caret,
        ButtonName::South
        | ButtonName::East
        | ButtonName::North
        | ButtonName::West
        | ButtonName::Start
        | ButtonName::LeftStick
        | ButtonName::RightStick
        | ButtonName::Paddle1
        | ButtonName::Paddle2
        | ButtonName::Paddle3
        | ButtonName::Paddle4
        | ButtonName::LeftTrigger
        | ButtonName::RightTrigger
        | ButtonName::DpadUp
        | ButtonName::DpadDown
        | ButtonName::DpadLeft
        | ButtonName::DpadRight => true,
    }
}

/// Twice the horizontal centre of a key, in row units.
fn centre(keys: &[Slot], index: usize) -> u32 {
    let start: u32 = keys.iter().take(index).map(|slot| u32::from(slot.width)).sum();
    let width = keys.get(index).map_or(0, |slot| u32::from(slot.width));
    start.saturating_mul(2).saturating_add(width)
}

/// The key covering a doubled horizontal position.
fn key_at(keys: &[Slot], doubled: u32) -> usize {
    let mut end = 0u32;
    for (index, slot) in keys.iter().enumerate() {
        end = end.saturating_add(u32::from(slot.width).saturating_mul(2));
        if doubled < end {
            return index;
        }
    }
    keys.len().saturating_sub(1)
}

/// Whether a transcript asks to open the keyboard.
#[must_use]
pub fn is_open_phrase(text: &str) -> bool {
    crate::tool_words::tool_word(text) == Some(crate::tool_words::ToolWord::Keyboard)
}

#[cfg(test)]
mod tests;
