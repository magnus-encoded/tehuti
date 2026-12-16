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

    pub fn discard(&mut self, core: &mut tehuti_core::State) {
        if self
            .steps
            .drain(..)
            .any(|step| matches!(step, PendingStep::Sequence(SequenceStep::Text { .. })))
        {
            core.forget_dictation();
        }
    }
}
