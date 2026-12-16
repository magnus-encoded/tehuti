use std::collections::VecDeque;

use tehuti_protocol::{KeyName, SequenceStep};

#[derive(Debug, Clone)]
pub(crate) enum PendingStep {
    Sequence(SequenceStep),
    KeyDown(KeyName),
    KeyUp(KeyName),
}

#[derive(Debug, Default)]
pub(crate) struct PendingSequence {
    steps: VecDeque<PendingStep>,
}

impl PendingSequence {
    pub(crate) fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.steps.len()
    }

    pub(crate) fn extend(&mut self, steps: &[PendingStep]) {
        self.steps.extend(steps.iter().cloned());
    }

    pub(crate) fn pop_front(&mut self) -> Option<PendingStep> {
        self.steps.pop_front()
    }

    pub(crate) fn discard(&mut self, core: &mut tehuti_core::State) {
        if self
            .steps
            .drain(..)
            .any(|step| matches!(step, PendingStep::Sequence(SequenceStep::Text { .. })))
        {
            core.forget_dictation();
        }
    }
}
