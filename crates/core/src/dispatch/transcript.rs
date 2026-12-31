use super::{Effect, preview::SpeechOutcome};
use tehuti_protocol::{Action, FuzzyMatch, Text};

#[derive(Debug, Default)]
pub struct Routed {
    pub matched: Option<String>,
    pub first: Option<Action>,
    pub fuzzy: Option<FuzzyMatch>,
}

#[derive(Debug)]
pub struct Transcript {
    number: u64,
    text: Text,
    routed: Routed,
}

impl Transcript {
    #[must_use]
    pub const fn new(number: u64, text: Text) -> Self {
        Self {
            number,
            text,
            routed: Routed {
                matched: None,
                first: None,
                fuzzy: None,
            },
        }
    }

    #[must_use]
    pub const fn number(&self) -> u64 {
        self.number
    }

    #[must_use]
    pub const fn text(&self) -> &Text {
        &self.text
    }

    pub fn note(&mut self, routed: Routed) {
        self.routed = routed;
    }

    #[must_use]
    pub fn settle(self, outcome: SpeechOutcome) -> Effect {
        Effect::SpeechRouted {
            number: self.number,
            text: self.text,
            outcome,
            matched: self.routed.matched,
            first: self.routed.first,
            fuzzy: self.routed.fuzzy,
        }
    }
}

#[derive(Debug, Default)]
pub struct Held(Option<Transcript>);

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
    #[must_use]
    pub const fn is_held(&self) -> bool {
        self.0.is_some()
    }

    #[must_use]
    pub const fn new(transcript: Transcript) -> Self {
        Self(Some(transcript))
    }

    pub const fn take(&mut self) -> Option<Transcript> {
        self.0.take()
    }

    pub const fn as_mut(&mut self) -> Option<&mut Transcript> {
        self.0.as_mut()
    }

    #[must_use]
    pub fn holds(&self, text: &Text) -> bool {
        self.0.as_ref().is_some_and(|held| held.text() == text)
    }
}
