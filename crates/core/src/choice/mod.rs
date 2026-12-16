//! The shared choice overlay: a question, its entries, and the layout that shows them.
//!
//! Callers describe a [`Choice`]; [`Open`] holds one on screen, takes pad input and
//! ends in an [`Outcome`]. Time and stick samples come in as arguments.

use crate::pad::{PadFamily, Role};
use core::ops::Range;
use core::time::Duration;
use tehuti_protocol::ButtonName;

/// One answer a choice offers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub label: String,
    /// A pictogram name for the entry, drawn beside the button glyph.
    pub symbol: Option<String>,
    /// Live state shown with the entry, such as `on` or `42%`.
    pub state: Option<String>,
}

impl Entry {
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            symbol: None,
            state: None,
        }
    }

    #[must_use]
    pub fn with_symbol(mut self, symbol: impl Into<String>) -> Self {
        self.symbol = Some(symbol.into());
        self
    }

    #[must_use]
    pub fn with_state(mut self, state: impl Into<String>) -> Self {
        self.state = Some(state.into());
        self
    }
}

/// What kind of question a choice asks; the layout rule reads it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    /// Yes or no: two entries on the confirm and back buttons.
    Confirm,
    /// A small fixed set, answered in one press.
    #[default]
    Fixed,
    /// A long, variable or named set, such as outputs or files.
    Named,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Up to four entries on the face buttons.
    Diamond,
    /// Up to eight entries on the face buttons and the d-pad.
    DoubleDiamond,
    /// Any number of entries: d-pad steps, the right stick scrolls fast.
    List,
}

impl Layout {
    /// The most entries the layout can show, `None` for no limit.
    #[must_use]
    pub const fn capacity(self) -> Option<usize> {
        match self {
            Self::Diamond => Some(DIAMOND_ORDER.len()),
            Self::DoubleDiamond => Some(DOUBLE_DIAMOND_ORDER.len()),
            Self::List => None,
        }
    }

    const fn holds(self, count: usize) -> bool {
        match self.capacity() {
            Some(capacity) => count <= capacity,
            None => true,
        }
    }
}

/// Combined confidence at which the user has enough ranked options.
pub const KEPT_PROBABILITY_TARGET: f64 = 0.95;
/// Minimum confidence for an option to appear in the shortened ranking.
pub const MIN_OPTION_PROBABILITY: f64 = 0.05;
/// Minimum confidence for an action to run without asking the user.
pub const RUN_PROBABILITY: f64 = 0.80;
/// Minimum lead over the runner-up to run without asking the user.
pub const RUN_MARGIN: f64 = 0.50;

/// Whether the user sees nothing, an automatic action, a yes/no question, or ranked options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfidenceDecision {
    NoOptions,
    Run(usize),
    Confirm { index: usize },
    Offer { kept: Range<usize>, layout: Layout },
}

/// Descending probabilities in `0..=1`: <https://github.com/magnus-encoded/tehuti/issues/964>.
#[must_use]
#[expect(
    clippy::float_arithmetic,
    reason = "Bounded probabilities use sums and margins."
)]
pub fn confidence_decision(probabilities: &[f64], destructive: bool) -> ConfidenceDecision {
    if probabilities.is_empty() {
        return ConfidenceDecision::NoOptions;
    }
    if let Some(&top) = probabilities.first() {
        let second = probabilities.get(1).copied().unwrap_or_default();
        if top >= RUN_PROBABILITY && top - second >= RUN_MARGIN {
            return if destructive {
                ConfidenceDecision::Confirm { index: 0 }
            } else {
                ConfidenceDecision::Run(0)
            };
        }
    }

    let mut sum = 0.0;
    let mut count = 0_usize;
    for &probability in probabilities {
        if sum >= KEPT_PROBABILITY_TARGET || probability < MIN_OPTION_PROBABILITY {
            break;
        }
        sum += probability;
        count = count.saturating_add(1);
    }
    if count == 0 {
        return ConfidenceDecision::Offer {
            kept: 0..probabilities.len(),
            layout: Layout::List,
        };
    }
    if count == 1 {
        return ConfidenceDecision::Confirm { index: 0 };
    }
    let layout = [Layout::Diamond, Layout::DoubleDiamond]
        .into_iter()
        .find(|layout| layout.holds(count))
        .unwrap_or(Layout::List);
    ConfidenceDecision::Offer {
        kept: 0..count,
        layout,
    }
}

/// How long a choice stays open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Timing {
    /// Open until an entry is picked or the choice is cancelled.
    #[default]
    UntilAnswered,
    /// Open while the button that opened it is held, then for this long after
    /// its release (see [`Open::opener_released`]); unanswered, it expires.
    AfterRelease(Duration),
}

/// A question for the pad: entries plus an optional layout hint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    question: String,
    kind: Kind,
    entries: Vec<Entry>,
    hint: Option<Layout>,
    timing: Timing,
    /// The slot of each entry, by index, when the caller placed them.
    placed: Vec<Slot>,
}

impl Choice {
    /// A [`Kind::Fixed`] choice; entries come most likely first.
    #[must_use]
    pub fn new(question: impl Into<String>, entries: Vec<Entry>) -> Self {
        Self {
            question: question.into(),
            kind: Kind::Fixed,
            entries,
            hint: None,
            timing: Timing::UntilAnswered,
            placed: Vec::new(),
        }
    }

    /// Entries on fixed slots, for sets whose position carries meaning, such
    /// as chords; unnamed slots stay empty. A slot named twice keeps its first entry.
    #[must_use]
    pub fn placed(question: impl Into<String>, slots: Vec<(Slot, Entry)>) -> Self {
        let mut placed = Vec::new();
        let mut entries = Vec::new();
        for (slot, entry) in slots {
            if !placed.contains(&slot) {
                placed.push(slot);
                entries.push(entry);
            }
        }
        Self {
            placed,
            ..Self::new(question, entries)
        }
    }

    /// Tehuti's confirmation dialog: `yes` on the confirm button, `refuse` on back.
    #[must_use]
    pub fn yes_no(question: impl Into<String>, yes: Entry, refuse: Entry) -> Self {
        Self {
            kind: Kind::Confirm,
            ..Self::new(question, vec![yes, refuse])
        }
    }

    /// Marks the entries as a long, variable or named set.
    #[must_use]
    pub fn named(mut self) -> Self {
        if self.kind == Kind::Fixed {
            self.kind = Kind::Named;
        }
        self
    }

    /// Asks for a layout; the rule keeps it when it holds every entry.
    #[must_use]
    pub const fn with_layout(mut self, layout: Layout) -> Self {
        self.hint = Some(layout);
        self
    }

    #[must_use]
    pub const fn with_timing(mut self, timing: Timing) -> Self {
        self.timing = timing;
        self
    }

    #[must_use]
    pub fn question(&self) -> &str {
        &self.question
    }

    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.kind
    }

    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    #[must_use]
    pub const fn timing(&self) -> Timing {
        self.timing
    }

    /// The layout rule: the same question always looks the same.
    #[must_use]
    pub fn layout(&self) -> Layout {
        let count = self.entries.len();
        if self.kind == Kind::Confirm {
            return Layout::Diamond;
        }
        if !self.placed.is_empty() {
            let face_only = self.placed.iter().all(|slot| DIAMOND_ORDER.contains(slot));
            return if face_only {
                Layout::Diamond
            } else {
                Layout::DoubleDiamond
            };
        }
        if let Some(hint) = self.hint.filter(|hint| hint.holds(count)) {
            return hint;
        }
        match self.kind {
            Kind::Named => Layout::List,
            Kind::Confirm | Kind::Fixed => [Layout::Diamond, Layout::DoubleDiamond]
                .into_iter()
                .find(|layout| layout.holds(count))
                .unwrap_or(Layout::List),
        }
    }
}

/// A place an entry can sit in a diamond layout, named by its button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    South,
    East,
    West,
    North,
    DpadDown,
    DpadRight,
    DpadLeft,
    DpadUp,
}

/// Diamond fill order, most to least comfortable.
pub const DIAMOND_ORDER: [Slot; 4] = [Slot::South, Slot::East, Slot::West, Slot::North];

/// Double diamond fill order: the face buttons, then the d-pad.
pub const DOUBLE_DIAMOND_ORDER: [Slot; 8] = [
    Slot::South,
    Slot::East,
    Slot::West,
    Slot::North,
    Slot::DpadDown,
    Slot::DpadRight,
    Slot::DpadLeft,
    Slot::DpadUp,
];

impl Slot {
    #[must_use]
    pub const fn button(self) -> ButtonName {
        match self {
            Self::South => ButtonName::South,
            Self::East => ButtonName::East,
            Self::West => ButtonName::West,
            Self::North => ButtonName::North,
            Self::DpadDown => ButtonName::DpadDown,
            Self::DpadRight => ButtonName::DpadRight,
            Self::DpadLeft => ButtonName::DpadLeft,
            Self::DpadUp => ButtonName::DpadUp,
        }
    }

    fn for_button(button: ButtonName) -> Option<Self> {
        DOUBLE_DIAMOND_ORDER
            .into_iter()
            .find(|slot| slot.button() == button)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Outcome {
    #[default]
    Pending,
    /// Index into [`Choice::entries`].
    Picked(usize),
    Cancelled,
    /// A [`Timing::AfterRelease`] window ran out unanswered.
    Expired,
}

/// Rows a list shows at once.
pub const LIST_ROWS: usize = 7;

/// Right stick deflection, in thousandths, below which the list does not scroll.
pub const SCROLL_DEADZONE: u32 = crate::stick_actions::RELEASE_DEFLECTION;

/// List rows per second at the deadzone edge and at full deflection.
pub const SCROLL_RATE: Range<u32> = 8..40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Window {
    Held,
    Closing(Duration),
}

/// A choice on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    choice: Choice,
    layout: Layout,
    outcome: Outcome,
    selected: usize,
    first: usize,
    window: Window,
    /// Fractional list rows, in thousandths, carried between stick samples.
    scroll_carry: i64,
}

impl Open {
    #[must_use]
    pub fn new(choice: Choice) -> Self {
        let layout = choice.layout();
        Self {
            choice,
            layout,
            outcome: Outcome::Pending,
            selected: 0,
            first: 0,
            window: Window::Held,
            scroll_carry: 0,
        }
    }

    #[must_use]
    pub const fn choice(&self) -> &Choice {
        &self.choice
    }

    #[must_use]
    pub const fn layout(&self) -> Layout {
        self.layout
    }

    #[must_use]
    pub const fn outcome(&self) -> Outcome {
        self.outcome
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.outcome == Outcome::Pending
    }

    /// Every slot of a diamond layout with the entry index it shows; empty
    /// slots render dim. Empty for a list.
    #[must_use]
    pub fn slots(&self, family: PadFamily) -> Vec<(Slot, Option<usize>)> {
        let order: &[Slot] = match self.layout {
            Layout::Diamond => &DIAMOND_ORDER,
            Layout::DoubleDiamond => &DOUBLE_DIAMOND_ORDER,
            Layout::List => &[],
        };
        order
            .iter()
            .map(|slot| (*slot, self.entry_at(*slot, family)))
            .collect()
    }

    fn entry_at(&self, slot: Slot, family: PadFamily) -> Option<usize> {
        let index = if self.choice.kind == Kind::Confirm {
            [Role::Confirm, Role::Back]
                .into_iter()
                .position(|role| family.button(role) == slot.button())?
        } else if self.choice.placed.is_empty() {
            DOUBLE_DIAMOND_ORDER.iter().position(|each| *each == slot)?
        } else {
            self.choice.placed.iter().position(|each| *each == slot)?
        };
        (index < self.choice.entries.len()).then_some(index)
    }

    /// The highlighted list row.
    #[must_use]
    pub const fn selected(&self) -> Option<usize> {
        match self.layout {
            Layout::List if self.selected < self.choice.entries.len() => Some(self.selected),
            Layout::List | Layout::Diamond | Layout::DoubleDiamond => None,
        }
    }

    /// The list rows on screen.
    #[must_use]
    pub fn visible(&self) -> Range<usize> {
        let end = self
            .first
            .saturating_add(LIST_ROWS)
            .min(self.choice.entries.len());
        self.first..end
    }

    /// A button press while the choice owns the pad. Every button is consumed.
    pub fn press(&mut self, button: ButtonName, family: PadFamily) {
        if !self.is_open() {
            return;
        }
        match self.layout {
            Layout::Diamond | Layout::DoubleDiamond => self.press_diamond(button, family),
            Layout::List => self.press_list(button, family),
        }
    }

    fn press_diamond(&mut self, button: ButtonName, family: PadFamily) {
        let slot =
            Slot::for_button(button).filter(|slot| self.slots(family).iter().any(|(each, _)| each == slot));
        if let Some(index) = slot.and_then(|slot| self.entry_at(slot, family)) {
            self.outcome = Outcome::Picked(index);
        } else if button == family.button(Role::Back) || button == ButtonName::Select {
            self.outcome = Outcome::Cancelled;
        }
    }

    fn press_list(&mut self, button: ButtonName, family: PadFamily) {
        if button == family.button(Role::Confirm) {
            if let Some(index) = self.selected() {
                self.outcome = Outcome::Picked(index);
            }
        } else if button == family.button(Role::Back) {
            self.outcome = Outcome::Cancelled;
        } else if button == ButtonName::DpadDown {
            self.step(1);
        } else if button == ButtonName::DpadUp {
            self.step(-1);
        }
    }

    fn step(&mut self, rows: i64) {
        let last = self.choice.entries.len().saturating_sub(1);
        let target = i64::try_from(self.selected)
            .unwrap_or(i64::MAX)
            .saturating_add(rows);
        self.selected = usize::try_from(target.max(0)).unwrap_or(usize::MAX).min(last);
        if self.selected < self.first {
            self.first = self.selected;
        }
        let rows_on_screen = LIST_ROWS.saturating_sub(1);
        if self.selected > self.first.saturating_add(rows_on_screen) {
            self.first = self.selected.saturating_sub(rows_on_screen);
        }
    }

    /// A right stick sample: `y` in thousandths of full travel, negative is up.
    /// A list scrolls faster the deeper the push; other layouts ignore it.
    pub fn right_stick(&mut self, y: i16, elapsed: Duration) {
        if !self.is_open() || self.layout != Layout::List {
            return;
        }
        let depth = u32::from(y.unsigned_abs());
        if depth < SCROLL_DEADZONE {
            self.scroll_carry = 0;
            return;
        }
        let travel = 1000_u32.saturating_sub(SCROLL_DEADZONE).max(1);
        let past = depth.saturating_sub(SCROLL_DEADZONE).min(travel);
        let span = SCROLL_RATE.end.saturating_sub(SCROLL_RATE.start);
        let rate = SCROLL_RATE
            .start
            .saturating_add(span.saturating_mul(past).checked_div(travel).unwrap_or_default());
        let millis = i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX);
        let thousandths = millis.saturating_mul(rate.into());
        let signed = if y < 0 {
            thousandths.saturating_neg()
        } else {
            thousandths
        };
        self.scroll_carry = self.scroll_carry.saturating_add(signed);
        let rows = self.scroll_carry / 1000;
        self.scroll_carry %= 1000;
        if rows != 0 {
            self.step(rows);
        }
    }

    /// The button that opened a [`Timing::AfterRelease`] choice was released:
    /// its window starts counting down.
    pub const fn opener_released(&mut self) {
        if let (Window::Held, Timing::AfterRelease(window)) = (self.window, self.choice.timing) {
            self.window = Window::Closing(window);
        }
    }

    pub fn tick(&mut self, elapsed: Duration) {
        let Window::Closing(remaining) = self.window else {
            return;
        };
        if !self.is_open() {
            return;
        }
        match remaining.checked_sub(elapsed).filter(|left| !left.is_zero()) {
            Some(left) => self.window = Window::Closing(left),
            None => self.outcome = Outcome::Expired,
        }
    }

    pub fn cancel(&mut self) {
        if self.is_open() {
            self.outcome = Outcome::Cancelled;
        }
    }
}

#[cfg(test)]
mod tests;
