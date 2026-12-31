//! Faults the drawing code notes while it draws text; the rules are in docs/text-faults.md.

use core::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

pub const INK_MIN: u8 = 16;

pub const OVERHANG: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Missing,
    Cut,
    Hidden,
    Edge,
}

impl Kind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Cut => "cut",
            Self::Hidden => "hidden",
            Self::Edge => "edge",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Fault {
    pub surface: &'static str,
    pub text: String,
    pub kind: Kind,
}

type Log = BTreeMap<&'static str, BTreeSet<Fault>>;

thread_local! {
    static LOG: RefCell<Log> = const { RefCell::new(BTreeMap::new()) };
}

pub fn begin(surface: &'static str) {
    LOG.with_borrow_mut(|log| {
        let _previous = log.insert(surface, BTreeSet::new());
    });
}

pub fn note(surface: &'static str, kind: Kind, text: &str) {
    LOG.with_borrow_mut(|log| {
        let _new = log.entry(surface).or_default().insert(Fault {
            surface,
            text: text.to_owned(),
            kind,
        });
    });
}

#[must_use]
pub fn faults_of(surface: &str) -> Vec<Fault> {
    LOG.with_borrow(|log| {
        log.iter()
            .filter(|(name, _)| **name == surface)
            .flat_map(|(_, faults)| faults.iter().cloned())
            .collect()
    })
}

#[must_use]
pub fn scene(shown: impl Fn(&str) -> bool) -> Vec<serde_json::Value> {
    LOG.with_borrow(|log| {
        log.iter()
            .filter(|(name, _)| shown(name))
            .flat_map(|(_, faults)| faults.iter())
            .map(|fault| {
                serde_json::json!({"surface": fault.surface, "text": fault.text, "fault": fault.kind.as_str()})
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
        begin("unit-surface");
        note("unit-surface", Kind::Cut, "text");
        note("unit-surface", Kind::Cut, "text");
        assert_eq!(faults_of("unit-surface").len(), 1, "one entry");
        begin("unit-surface");
        assert!(faults_of("unit-surface").is_empty(), "forgotten");
    }

    #[test]
    fn the_scene_lists_only_the_surfaces_on_screen() {
        begin("unit-shown");
        begin("unit-closed");
        note("unit-shown", Kind::Missing, "a");
        note("unit-closed", Kind::Missing, "b");
        let entries = scene(|name| name == "unit-shown");
        assert_eq!(
            entries,
            vec![serde_json::json!({"surface": "unit-shown", "text": "a", "fault": "missing"})]
        );
    }
}
