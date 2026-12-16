use std::collections::VecDeque;

use tehuti_protocol::{KeyName, SequenceStep};

#[derive(Debug, Clone)]
pub enum PendingStep {
    Sequence(SequenceStep),
    KeyDown(KeyName),
    KeyUp(KeyName),
}

#[derive(Debug, Default)]
pub struct PendingSequence {
    steps: VecDeque<PendingStep>,
}

impl PendingSequence {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn extend(&mut self, steps: &[PendingStep]) {
        self.steps.extend(steps.iter().cloned());
    }

    pub fn pop_front(&mut self) -> Option<PendingStep> {
        self.steps.pop_front()
    }

    pub fn discard(&mut self, core: &mut tehuti_core::State) -> Vec<KeyName> {
        let mut releases = Vec::new();
        let mut dropped_text = false;
        for step in self.steps.drain(..) {
            match step {
                PendingStep::KeyUp(key) => releases.push(key),
                PendingStep::Sequence(SequenceStep::Text { .. }) => dropped_text = true,
                PendingStep::Sequence(SequenceStep::Key { .. }) | PendingStep::KeyDown(_) => {}
            }
        }
        if dropped_text {
            core.forget_dictation();
        }
        releases
    }
}
