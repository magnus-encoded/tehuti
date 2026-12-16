use std::collections::VecDeque;

use tehuti_protocol::{KeyName, SequenceStep};

#[derive(Debug, Clone)]
pub(super) enum PendingStep {
    Sequence(SequenceStep),
    KeyDown(KeyName),
    KeyUp(KeyName),
}

#[derive(Debug, Default)]
pub(super) struct PendingSequence {
    steps: VecDeque<PendingStep>,
}

impl PendingSequence {
    pub(super) fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.steps.len()
    }

    pub(super) fn extend(&mut self, steps: &[PendingStep]) {
        self.steps.extend(steps.iter().cloned());
    }

    pub(super) fn pop_front(&mut self) -> Option<PendingStep> {
        self.steps.pop_front()
    }

    pub(super) fn discard(&mut self, core: &mut tehuti_core::State) {
        if self
            .steps
            .drain(..)
            .any(|step| matches!(step, PendingStep::Sequence(SequenceStep::Text { .. })))
        {
            core.forget_dictation();
        }
    }
}
