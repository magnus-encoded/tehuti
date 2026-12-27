//! Pure launcher ranking, controller selection and conservative automatic picking.
use crate::choice_list::{Candidate, Choice, List, Slots};
use crate::unit_verbs::DestinationKind;
use core::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Safety {
    Focus,
    Launch,
    Prompts,
    Changes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub name: String,
    pub extra_names: Vec<String>,
    pub keywords: Vec<String>,
    pub route: String,
    pub open: bool,
    pub focused: bool,
    pub safety: Safety,
    /// A settings page: ranks below applications when the match is otherwise equal.
    pub settings: bool,
}

impl Destination {
    fn names(&self) -> impl Iterator<Item = &str> {
        core::iter::once(self.name.as_str()).chain(self.extra_names.iter().map(String::as_str))
    }

    fn names_and_keywords(&self) -> impl Iterator<Item = &str> {
        self.names().chain(self.keywords.iter().map(String::as_str))
    }

    /// How well typed text matches: the name itself beats its words, which beat generic names and keywords.
    fn typed_score(&self, folded: &str) -> u16 {
        let name = tehuti_protocol::fold_phrase(&self.name);
        let by_name = if name == folded {
            1200_u16
        } else if name.starts_with(folded) {
            1000
        } else if name.split_whitespace().any(|word| word.starts_with(folded))
            || name.contains(&format!(" {folded}"))
        {
            900
        } else if name.contains(folded) {
            700
        } else {
            0
        };
        let by_extra = self
            .extra_names
            .iter()
            .chain(&self.keywords)
            .map(|extra| {
                let extra = tehuti_protocol::fold_phrase(extra);
                if extra.starts_with(folded) {
                    500_u16
                } else if extra.contains(folded) {
                    400
                } else {
                    0
                }
            })
            .max()
            .unwrap_or_default();
        let score = by_name.max(by_extra);
        if self.settings {
            score.saturating_sub(50)
        } else {
            score
        }
    }
}

fn closest<'a>(names: impl Iterator<Item = &'a str>, folded: &str) -> u16 {
    names
        .map(|name| tehuti_protocol::similarity(folded, &tehuti_protocol::fold_phrase(name)))
        .max()
        .unwrap_or_default()
}

fn exact<'a>(mut names: impl Iterator<Item = &'a str>, normalized: &str) -> bool {
    names.any(|name| normalized == tehuti_protocol::normalize_phrase(name))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checks {
    pub heard: bool,
    pub matched: bool,
    pub safe: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launcher {
    list: List,
    destinations: Vec<Destination>,
    indices: Vec<usize>,
    checks: Checks,
    elapsed: Option<Duration>,
    jev_elapsed: Option<Duration>,
    interrupted: bool,
    enabled: bool,
    delay: Duration,
    invitation: bool,
    origin: Origin,
    kind: DestinationKind,
    open_for: Duration,
    usage: Option<Box<Usage>>,
}

/// How the query arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Spoken,
    Typed,
}

/// How one launcher use ended. Ranks count from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    Chosen {
        rank: usize,
    },
    Cancelled,
    /// Speech arrived while open and a new launcher took its place.
    Replaced,
}

/// One finished launcher use: the heard query, the ranked candidate names and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    pub query: String,
    pub candidates: Vec<String>,
    pub ending: Ending,
    /// Time from the transcript opening the launcher to its ending.
    pub since_transcript: Duration,
}

/// Counts over logged launcher uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub uses: usize,
    pub chosen: usize,
    pub first_rank: usize,
    pub cancelled: usize,
    pub replaced: usize,
    /// Heard query and the chosen name, where the two differ after normalizing.
    pub mishears: Vec<(String, String)>,
}

impl Report {
    #[must_use]
    pub fn from_uses(uses: &[Usage]) -> Self {
        let mut report = Self {
            uses: uses.len(),
            ..Self::default()
        };
        for usage in uses {
            match usage.ending {
                Ending::Chosen { rank } => {
                    report.chosen = report.chosen.saturating_add(1);
                    if rank == 1 {
                        report.first_rank = report.first_rank.saturating_add(1);
                    }
                    if let Some(name) = rank.checked_sub(1).and_then(|index| usage.candidates.get(index))
                        && tehuti_protocol::normalize_phrase(name)
                            != tehuti_protocol::normalize_phrase(&usage.query)
                    {
                        report.mishears.push((usage.query.clone(), name.clone()));
                    }
                }
                Ending::Cancelled => report.cancelled = report.cancelled.saturating_add(1),
                Ending::Replaced => report.replaced = report.replaced.saturating_add(1),
            }
        }
        report
    }
}

impl Launcher {
    #[must_use]
    pub fn new(query: &str, destinations: Vec<Destination>, heard: Option<u16>) -> Self {
        let rows = local_ranking(query, &destinations);
        Self::ranked(query, destinations, heard, rows)
    }

    /// A launcher filtered by what was typed so far: names that start with or contain the text, prefix matches first.
    #[must_use]
    pub fn typed(query: &str, destinations: Vec<Destination>) -> Self {
        let rows = typed_ranking(query, &destinations);
        let mut launcher = Self::ranked(query, destinations, None, rows);
        launcher.origin = Origin::Typed;
        launcher.decorate();
        launcher
    }

    fn ranked(
        query: &str,
        destinations: Vec<Destination>,
        heard: Option<u16>,
        mut rows: Vec<(usize, u16)>,
    ) -> Self {
        rows.truncate(5);
        let normalized = tehuti_protocol::normalize_phrase(query);
        let folded = tehuti_protocol::fold_phrase(query);
        let found = |row: &(usize, u16)| destinations.get(row.0);
        let clear_of = |first: &(usize, u16), other: &(usize, u16)| {
            let only_a_keyword = found(first).is_some_and(|named| exact(named.names(), &normalized))
                && found(other).is_some_and(|rival| closest(rival.names(), &folded) < 900);
            only_a_keyword || first.1.saturating_sub(other.1) >= 100
        };
        let matched = rows.split_first().is_some_and(|(first, rest)| {
            found(first).is_some_and(|named| closest(named.names_and_keywords(), &folded) >= 850)
                && rest.iter().all(|other| clear_of(first, other))
        });
        let safe = rows
            .first()
            .and_then(|(index, _)| destinations.get(*index))
            .is_some_and(|destination| destination.safety != Safety::Changes);
        let checks = Checks {
            heard: heard.is_some_and(|value| value >= 900),
            matched,
            safe,
        };
        let elapsed = (checks.heard && checks.matched && checks.safe).then_some(Duration::ZERO);
        let indices: Vec<_> = rows.into_iter().map(|(index, _)| index).collect();
        let list = List::ordered(Slots {
            title: "Open".into(),
            heard: query.into(),
            action: "Open".into(),
            candidates: indices
                .iter()
                .filter_map(|index| destinations.get(*index))
                .map(|destination| Candidate {
                    name: destination.name.clone(),
                    meta: Some(destination.route.clone()),
                })
                .collect(),
            ..Slots::default()
        });
        let mut launcher = Self {
            list,
            destinations,
            indices,
            checks,
            elapsed,
            jev_elapsed: None,
            interrupted: false,
            enabled: true,
            delay: Duration::from_secs(5),
            invitation: false,
            origin: Origin::Spoken,
            kind: DestinationKind::Application,
            open_for: Duration::ZERO,
            usage: None,
        };
        launcher.decorate();
        launcher
    }

    /// The session-start prompt: nothing is open yet, so speech without a verb opens.
    /// `button` names this controller's push-to-talk button; `None` means no controller.
    #[must_use]
    pub fn invitation(button: Option<&str>) -> Self {
        let (title, scopes) = button.map_or_else(
            || {
                (
                    "No controller connected".to_owned(),
                    vec![
                        "Connect a controller to speak,".to_owned(),
                        "or type what to open and press Enter.".to_owned(),
                    ],
                )
            },
            |button| {
                (
                    format!("Hold {button} and speak"),
                    vec![
                        "Say what to open, for example:".to_owned(),
                        "“firefox”  ·  “open terminal”  ·  “work on notes”".to_owned(),
                    ],
                )
            },
        );
        let mut slots = Slots {
            title,
            action: "Open".into(),
            ..Slots::default()
        };
        slots.scopes = scopes;
        let mut launcher = Self::new("", Vec::new(), None);
        launcher.list = List::ordered(slots);
        launcher.invitation = true;
        launcher.decorate();
        launcher
    }

    #[must_use]
    pub const fn is_invitation(&self) -> bool {
        self.invitation
    }

    pub fn set_scope(&mut self, kind: DestinationKind, level: &str, focused_app: Option<&str>) {
        self.kind = kind;
        let query = &self.list.slots().heard;
        let title = match kind {
            DestinationKind::Application => format!("Open {query}"),
            DestinationKind::Project => format!("Work on {query}"),
            DestinationKind::Creation if query.is_empty() => "New what?".into(),
            DestinationKind::Creation => format!("New {query}"),
        };
        let scope = focused_app.map_or_else(|| level.to_owned(), |app| format!("{level} · {app}"));
        self.list.set_scope(title, vec![scope]);
        self.decorate();
    }

    #[must_use]
    pub const fn list(&self) -> &List {
        &self.list
    }

    #[must_use]
    pub fn jev_request(
        &mut self,
        enabled: bool,
        key_present: bool,
        level: &str,
        focused_app: Option<&str>,
    ) -> Option<JevRequest> {
        if !enabled || !key_present || self.indices.is_empty() {
            return None;
        }
        self.jev_elapsed = Some(Duration::ZERO);
        Some(JevRequest {
            query: self.list.slots().heard.clone(),
            level: level.into(),
            focused_app: focused_app.map(str::to_owned),
            candidates: self
                .list
                .candidates()
                .iter()
                .map(|row| row.candidate.clone())
                .collect(),
        })
    }

    pub fn jev_reply(&mut self, confidences: &[u16]) {
        if !self.list.is_open()
            || self.interrupted
            || self
                .jev_elapsed
                .take()
                .is_none_or(|elapsed| elapsed > Duration::from_millis(1500))
            || confidences.len() != self.indices.len()
            || confidences.iter().any(|score| *score > 1000)
        {
            return;
        }
        let mut ranked: Vec<_> = self
            .indices
            .iter()
            .copied()
            .zip(confidences.iter().copied())
            .collect();
        ranked.sort_by_key(|row| core::cmp::Reverse(row.1));
        self.checks.matched = ranked.first().is_some_and(|first| {
            first.1 >= 850
                && ranked
                    .get(1)
                    .is_none_or(|second| first.1.saturating_sub(second.1) >= 100)
        });
        self.indices = ranked.into_iter().map(|(index, _)| index).collect();
        self.checks.safe = self
            .indices
            .first()
            .and_then(|index| self.destinations.get(*index))
            .is_some_and(|row| row.safety != Safety::Changes);
        let mut slots = self.list.slots().clone();
        slots.candidates = self
            .indices
            .iter()
            .filter_map(|index| self.destinations.get(*index))
            .map(|row| Candidate {
                name: row.name.clone(),
                meta: Some(row.route.clone()),
            })
            .collect();
        self.list = List::ordered(slots);
        self.elapsed = if self.enabled && self.checks.heard && self.checks.matched && self.checks.safe {
            Some(Duration::ZERO)
        } else {
            None
        };
        self.decorate();
    }

    fn decorate(&mut self) {
        let fill = self.elapsed.map_or(0, |elapsed| {
            u16::try_from(
                elapsed
                    .as_millis()
                    .saturating_mul(1000)
                    .checked_div(self.delay.as_millis())
                    .unwrap_or_default()
                    .min(1000),
            )
            .unwrap_or_default()
        });
        self.list.decorate(self.footer_text(), fill);
    }

    /// The original destination for a row in the ranked list.
    #[must_use]
    pub fn candidate_destination(&self, index: usize) -> Option<usize> {
        self.indices.get(index).copied()
    }

    pub fn confirm(&mut self) -> Option<usize> {
        if !self.list.is_open() {
            return None;
        }
        self.list.confirm();
        match self.list.selected()? {
            Choice::Candidate(index) => {
                if !self.list.is_open() {
                    self.finish(Ending::Chosen {
                        rank: index.saturating_add(1),
                    });
                }
                self.candidate_destination(index)
            }
            Choice::Create => None,
        }
    }

    fn finish(&mut self, ending: Ending) {
        if self.invitation || self.usage.is_some() {
            return;
        }
        self.usage = Some(Box::new(Usage {
            query: self.list.slots().heard.clone(),
            candidates: self
                .list
                .candidates()
                .iter()
                .map(|row| row.candidate.name.clone())
                .collect(),
            ending,
            since_transcript: self.open_for,
        }));
    }

    /// The finished use, once, after a confirm, cancel or replacement. The invitation has none.
    pub fn take_usage(&mut self) -> Option<Usage> {
        self.usage.take().map(|usage| *usage)
    }

    /// Ends this use because new speech opens another launcher.
    pub fn replace(&mut self) {
        if self.list.is_open() {
            self.list.cancel();
            self.finish(Ending::Replaced);
        }
    }

    #[must_use]
    pub const fn checks(&self) -> Checks {
        self.checks
    }

    #[must_use]
    pub fn footer(&self) -> &str {
        self.list.footer()
    }

    fn empty_message(&self) -> String {
        let query = self.list.slots().heard.trim();
        match self.kind {
            DestinationKind::Application if query.is_empty() => "Nothing found".into(),
            DestinationKind::Application => format!("No app called {query}"),
            DestinationKind::Project if query.is_empty() => "No projects found".into(),
            DestinationKind::Project => format!("No project called {query}"),
            DestinationKind::Creation if query.is_empty() => "Nothing to create".into(),
            DestinationKind::Creation => format!("No way to create {query}"),
        }
    }

    fn footer_text(&self) -> String {
        let message = if self.invitation {
            "Nothing is open yet"
        } else if self.indices.is_empty() {
            return self.empty_message();
        } else if matches!(self.origin, Origin::Typed) {
            "Enter to open"
        } else if !self.enabled {
            "Auto-pick is off"
        } else if !self.checks.heard {
            "Not sure what I heard"
        } else if !self.checks.matched {
            "Close call"
        } else if !self.checks.safe {
            "Requires confirmation"
        } else if self.elapsed.is_none() {
            "Confirm to open"
        } else {
            "Opening automatically"
        };
        message.into()
    }

    pub fn configure(&mut self, enabled: bool, delay: Duration) {
        self.enabled = enabled;
        self.delay = delay.max(Duration::from_millis(1));
        if !enabled {
            self.elapsed = None;
        }
        self.decorate();
    }

    pub fn stop_timer(&mut self) {
        self.elapsed = None;
        self.interrupted = true;
        self.decorate();
    }

    pub fn tick(&mut self, elapsed: Duration) -> Option<usize> {
        if !self.list.is_open() {
            return None;
        }
        self.open_for = self.open_for.saturating_add(elapsed);
        if let Some(age) = &mut self.jev_elapsed {
            *age = age.saturating_add(elapsed);
        }
        let current = self.elapsed.as_mut()?;
        *current = current.saturating_add(elapsed);
        if *current >= self.delay {
            self.confirm()
        } else {
            self.decorate();
            None
        }
    }

    pub fn move_selection(&mut self, down: bool) {
        self.stop_timer();
        self.list.move_selection(down);
    }
    pub fn cancel(&mut self) {
        if self.list.is_open() {
            self.list.cancel();
            self.finish(Ending::Cancelled);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JevRequest {
    pub query: String,
    pub level: String,
    pub focused_app: Option<String>,
    pub candidates: Vec<Candidate>,
}

fn typed_ranking(query: &str, destinations: &[Destination]) -> Vec<(usize, u16)> {
    let folded = tehuti_protocol::fold_phrase(query);
    if folded.is_empty() {
        return Vec::new();
    }
    let mut rows: Vec<_> = destinations
        .iter()
        .enumerate()
        .filter_map(|(index, destination)| {
            let score = destination.typed_score(&folded);
            (score > 0).then_some((
                index,
                score
                    .saturating_add(if destination.open { 80 } else { 0 })
                    .saturating_add(if destination.focused { 80 } else { 0 }),
            ))
        })
        .collect();
    rows.sort_by_key(|row| core::cmp::Reverse(row.1));
    rows
}

fn local_ranking(query: &str, destinations: &[Destination]) -> Vec<(usize, u16)> {
    let normalized = tehuti_protocol::normalize_phrase(query);
    let folded = tehuti_protocol::fold_phrase(query);
    let mut rows: Vec<_> = destinations
        .iter()
        .enumerate()
        .filter_map(|(index, destination)| {
            let score = closest(destination.names_and_keywords(), &folded);
            let exact = exact(destination.names_and_keywords(), &normalized);
            (exact || (folded.chars().count() >= tehuti_protocol::MIN_FUZZY_LETTERS && score >= 500))
                .then_some((
                    index,
                    score
                        .saturating_add(if destination.open { 80 } else { 0 })
                        .saturating_add(if destination.focused { 80 } else { 0 }),
                ))
        })
        .collect();
    rows.sort_by_key(|row| {
        let found = destinations.get(row.0);
        core::cmp::Reverse((
            found.is_some_and(|named| exact(named.names(), &normalized)),
            found.is_some_and(|known| exact(known.names_and_keywords(), &normalized)),
            row.1,
        ))
    });
    rows
}
