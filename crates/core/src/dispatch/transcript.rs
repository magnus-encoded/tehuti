use super::{Effect, preview::SpeechOutcome};
use tehuti_protocol::{Action, FuzzyMatch, Text};

#[derive(Debug, Default)]
pub struct Routed {
    pub matched: Option<String>,
    pub first: Option<Action>,
    pub fuzzy: Option<FuzzyMatch>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    Secret,
    Words {
        text: Text,
        matched: Option<String>,
        first: Option<Action>,
        /// The phrase the transcript matched only fuzzily, when that match routed it.
        fuzzy: Option<FuzzyMatch>,
    },
}

#[derive(Debug)]
pub struct Transcript {
    number: Option<u64>,
    text: Text,
    secret: bool,
    routed: Routed,
}

impl Transcript {
    #[must_use]
    pub const fn new(number: Option<u64>, text: Text, secret: bool) -> Self {
        Self {
            number,
            text,
            secret,
            routed: Routed {
                matched: None,
                first: None,
                fuzzy: None,
            },
        }
    }

    #[must_use]
    pub const fn number(&self) -> Option<u64> {
        self.number
    }

    #[must_use]
    pub const fn text(&self) -> &Text {
        &self.text
    }

    pub(super) fn reroute(&mut self, text: &Text) {
        self.text.clone_from(text);
    }

    pub fn note(&mut self, routed: Routed) {
        self.routed = routed;
    }

    #[must_use]
    pub fn settle(self, outcome: SpeechOutcome, password_field_active: bool) -> Effect {
        if self.secret || password_field_active {
            return Effect::SpeechRouted {
                number: self.number,
                said: Said::Secret,
                outcome,
            };
        }
        Effect::SpeechRouted {
            number: self.number,
            said: Said::Words {
                text: self.text,
                matched: self.routed.matched,
                first: self.routed.first,
                fuzzy: self.routed.fuzzy,
            },
            outcome,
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
    pub fn number(&self) -> Option<u64> {
        self.0.as_ref().and_then(Transcript::number)
    }

    #[must_use]
    pub fn holds(&self, text: &Text) -> bool {
        self.0.as_ref().is_some_and(|held| held.text() == text)
    }
}
