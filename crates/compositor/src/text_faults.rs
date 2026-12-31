//! Faults the drawing code notes while it draws text; the rules are in docs/text-faults.md.

use core::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

pub const INK_MIN: u8 = 16;

pub const UNJUDGED: &str = "drawn without a judged canvas";

pub const INK_SOLID: u8 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Surface {
    Bar,
    Ticker,
    Notice,
    Settings,
    Launcher,
    Choice,
    CommandOverlay,
    Adjuster,
    Keyboard,
}

impl Surface {
    pub const ALL: [Self; 9] = [
        Self::Bar,
        Self::Ticker,
        Self::Notice,
        Self::Settings,
        Self::Launcher,
        Self::Choice,
        Self::CommandOverlay,
        Self::Adjuster,
        Self::Keyboard,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bar => "bar",
            Self::Ticker => "ticker",
            Self::Notice => "notice",
            Self::Settings => "settings",
            Self::Launcher => "launcher",
            Self::Choice => "choice",
            Self::CommandOverlay => "command_overlay",
            Self::Adjuster => "adjuster",
            Self::Keyboard => "keyboard",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Missing,
    Cut,
    Hidden,
    Edge,
    Overlap,
    Bare,
    Unjudged,
}

impl Kind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Cut => "cut",
            Self::Hidden => "hidden",
            Self::Edge => "edge",
            Self::Overlap => "overlap",
            Self::Bare => "bare",
            Self::Unjudged => "unjudged",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Fault {
    pub surface: Surface,
    pub text: String,
    pub kind: Kind,
}

type Log = BTreeMap<Surface, BTreeMap<Kind, BTreeSet<String>>>;

thread_local! {
    static LOG: RefCell<Log> = const { RefCell::new(BTreeMap::new()) };
    static DRAWN: RefCell<BTreeSet<Surface>> = const { RefCell::new(BTreeSet::new()) };
}

#[derive(Debug)]
pub struct Pass(Surface);

impl Pass {
    #[must_use]
    pub const fn surface(&self) -> Surface {
        self.0
    }
}

#[must_use]
pub(crate) fn begin(surface: Surface) -> Pass {
    LOG.with_borrow_mut(|log| {
        let _previous = log.insert(surface, BTreeMap::new());
    });
    Pass(surface)
}

#[must_use]
pub(crate) fn resume(surface: Surface) -> Pass {
    LOG.with_borrow_mut(|log| {
        let _kept = log.entry(surface).or_default();
    });
    Pass(surface)
}

#[cfg(test)]
pub(crate) fn forget_all() {
    LOG.with_borrow_mut(BTreeMap::clear);
    DRAWN.with_borrow_mut(BTreeSet::clear);
}

pub fn drawn(surface: Surface, now: bool) {
    DRAWN.with_borrow_mut(|set| {
        if now {
            let _new = set.insert(surface);
        } else {
            let _old = set.remove(&surface);
        }
    });
}

pub fn note(surface: Surface, kind: Kind, text: &str) {
    LOG.with_borrow_mut(|log| {
        let texts = log.entry(surface).or_default().entry(kind).or_default();
        if !texts.contains(text) {
            let _new = texts.insert(text.to_owned());
        }
    });
}

fn listed(log: &Log, surface: Surface) -> Vec<Fault> {
    log.get(&surface)
        .into_iter()
        .flat_map(|kinds| {
            kinds.iter().flat_map(move |(kind, texts)| {
                texts.iter().map(move |text| Fault {
                    surface,
                    text: text.clone(),
                    kind: *kind,
                })
            })
        })
        .collect()
}

#[must_use]
pub fn faults_of(surface: Surface) -> Vec<Fault> {
    LOG.with_borrow(|log| listed(log, surface))
}

#[must_use]
pub fn scene(shown: impl Fn(Surface) -> bool) -> Vec<serde_json::Value> {
    LOG.with_borrow(|log| {
        Surface::ALL
            .into_iter()
            .filter(|surface| {
                if *surface == Surface::Ticker {
                    DRAWN.with_borrow(|set| set.contains(surface))
                } else {
                    shown(*surface)
                }
            })
            .flat_map(|surface| {
                let mut faults = listed(log, surface);
                if surface != Surface::Ticker && !log.contains_key(&surface) {
                    faults.push(Fault {
                        surface,
                        text: UNJUDGED.to_owned(),
                        kind: Kind::Unjudged,
                    });
                }
                faults
            })
            .map(|fault| {
                serde_json::json!({"surface": fault.surface.name(), "text": fault.text, "fault": fault.kind.as_str()})
            })
            .collect()
    })
}

#[must_use]
pub const fn on_edge(column: usize, row: usize, width: usize, height: usize) -> bool {
    column == 0 || row == 0 || column.saturating_add(1) >= width || row.saturating_add(1) >= height
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_drawing_forgets_the_old_list_and_a_repeat_is_listed_once() {
        let _pass = begin(Surface::Notice);
        note(Surface::Notice, Kind::Cut, "text");
        note(Surface::Notice, Kind::Cut, "text");
        assert_eq!(faults_of(Surface::Notice).len(), 1, "one entry");
        let _again = begin(Surface::Notice);
        assert!(faults_of(Surface::Notice).is_empty(), "forgotten");
    }

    #[test]
    fn a_surface_on_screen_that_never_began_a_drawing_is_unjudged() {
        let entries = scene(|surface| surface == Surface::Adjuster);
        assert_eq!(
            entries,
            vec![serde_json::json!({"surface": "adjuster", "text": UNJUDGED, "fault": "unjudged"})]
        );
        let _pass = begin(Surface::Adjuster);
        assert!(scene(|surface| surface == Surface::Adjuster).is_empty(), "begun");
    }

    #[test]
    fn the_ticker_is_listed_only_while_the_bar_draws_it_and_is_never_unjudged() {
        drawn(Surface::Ticker, false);
        assert!(
            scene(|_| true).iter().all(|entry| entry["surface"] != "ticker"),
            "no room"
        );
        drawn(Surface::Ticker, true);
        let _pass = begin(Surface::Ticker);
        note(Surface::Ticker, Kind::Missing, "x");
        let listed = scene(|surface| surface == Surface::Ticker);
        assert_eq!(listed.len(), 1);
        drawn(Surface::Ticker, false);
    }

    #[test]
    fn resuming_a_drawing_keeps_what_it_found() {
        let _first = begin(Surface::Choice);
        let resumed = resume(Surface::Choice);
        assert_eq!(resumed.surface(), Surface::Choice);
        note(Surface::Choice, Kind::Cut, "kept");
        let _again = resume(Surface::Choice);
        assert_eq!(
            faults_of(Surface::Choice).len(),
            1,
            "resuming keeps what was found"
        );
    }

    #[test]
    fn the_scene_lists_only_the_surfaces_on_screen() {
        let _bar = begin(Surface::Bar);
        let _settings = begin(Surface::Settings);
        note(Surface::Bar, Kind::Missing, "a");
        note(Surface::Settings, Kind::Missing, "b");
        let entries = scene(|surface| surface == Surface::Bar);
        assert_eq!(
            entries,
            vec![serde_json::json!({"surface": "bar", "text": "a", "fault": "missing"})]
        );
    }
}
