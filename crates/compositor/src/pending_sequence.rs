use std::collections::VecDeque;

use tehuti_protocol::{KeyName, SequenceStep};

#[derive(Debug, Clone)]
#[expect(
    clippy::redundant_pub_crate,
    reason = "queued steps stay internal to the compositor"
)]
pub(super) enum PendingStep {
    Sequence(SequenceStep),
    KeyDown(KeyName),
    KeyUp(KeyName),
}

#[derive(Debug, Default)]
#[expect(
    clippy::redundant_pub_crate,
    reason = "the pending queue stays internal to the compositor"
)]
pub(super) struct PendingSequence {
    steps: VecDeque<PendingStep>,
}

impl PendingSequence {
    pub(super) const fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub(super) const fn len(&self) -> usize {
        self.steps.len()
    }

    pub(super) fn extend(&mut self, steps: &[PendingStep]) {
        self.steps.extend(steps.iter().cloned());
    }

    pub(super) fn pop_front(&mut self) -> Option<PendingStep> {
        self.steps.pop_front()
    }

    pub(super) fn discard(&mut self, core: &mut tehuti_core::State) -> Vec<KeyName> {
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
