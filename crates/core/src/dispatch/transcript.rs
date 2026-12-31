//! A transcript the dispatcher owes exactly one outcome.

use super::{Effect, preview::SpeechOutcome};
use tehuti_protocol::{Action, FuzzyMatch, Text};

/// What routing found for a transcript, reported with its outcome.
#[derive(Debug, Default)]
pub(crate) struct Routed {
    pub(crate) matched: Option<String>,
    pub(crate) first: Option<Action>,
    pub(crate) fuzzy: Option<FuzzyMatch>,
}

/// Not `Clone`: [`Transcript::settle`] uses it up, and nothing else builds [`Effect::SpeechRouted`].
#[derive(Debug)]
pub(crate) struct Transcript {
    id: u64,
    text: Text,
    routed: Routed,
}

impl Transcript {
    pub(crate) const fn new(id: u64, text: Text) -> Self {
        Self {
            id,
            text,
            routed: Routed {
                matched: None,
                first: None,
                fuzzy: None,
            },
        }
    }

    pub(crate) const fn id(&self) -> u64 {
        self.id
    }

    pub(crate) const fn text(&self) -> &Text {
        &self.text
    }

    pub(crate) fn note(&mut self, routed: Routed) {
        self.routed = routed;
    }

    pub(crate) fn settle(self, outcome: SpeechOutcome) -> Effect {
        Effect::SpeechRouted {
            id: self.id,
            text: self.text,
            outcome,
            matched: self.routed.matched,
            first: self.routed.first,
            fuzzy: self.routed.fuzzy,
        }
    }
}

/// Where a state keeps a transcript it owes an outcome.
///
/// A clone is a snapshot and holds none, so a token is never duplicated; states compare equal
/// whatever they hold.
#[derive(Debug, Default)]
pub(crate) struct Held(Option<Transcript>);

impl Clone for Held {
    fn clone(&self) -> Self {
        Self(None)
    }
}

impl PartialEq for Held {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for Held {}

impl Held {
    pub(crate) const fn new(transcript: Transcript) -> Self {
        Self(Some(transcript))
    }

    pub(crate) const fn take(&mut self) -> Option<Transcript> {
        self.0.take()
    }

    pub(crate) const fn as_mut(&mut self) -> Option<&mut Transcript> {
        self.0.as_mut()
    }

    pub(crate) fn holds(&self, text: &Text) -> bool {
        self.0.as_ref().is_some_and(|held| held.text() == text)
    }
}
