//! Deterministic capture lifecycle and transcript admission.

use tehuti_protocol::Text;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpeechState {
    available: bool,
    pub(crate) held: bool,
    next_session: u64,
    recording: Option<u64>,
    pending: Option<u64>,
    tapped: Option<u64>,
}

const TEST_BIT: u64 = 1 << 63;

impl SpeechState {
    const fn allocate(&mut self) -> Option<u64> {
        let session = self.next_session;
        if session >= TEST_BIT {
            return None;
        }
        self.next_session = session.saturating_add(1);
        Some(session)
    }

    pub(crate) const fn set_available(&mut self, available: bool) {
        self.available = available;
    }

    pub(crate) fn test_session(&mut self) -> Option<u64> {
        self.allocate().map(|session| session | TEST_BIT)
    }

    #[must_use]
    pub const fn recording(&self) -> Option<u64> {
        self.recording
    }

    #[must_use]
    pub const fn writing(&self) -> Option<u64> {
        self.pending
    }

    #[must_use]
    pub const fn awaits(&self, session: u64) -> bool {
        matches!(self.pending, Some(pending) if pending == session)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechInput {
    Press,
    Release,
    Tap,
    Cancel,
    Disconnected,
    Unavailable,
    Available,
    Interim { session: u64, text: Text },
    Transcript { session: u64, text: Text },
    Failed { session: u64, reason: SpeechFailure },
}

impl SpeechInput {
    pub(crate) const fn is_test_reply(&self) -> bool {
        matches!(self, Self::Transcript {session, ..} | Self::Interim {session, ..} | Self::Failed {session, ..} if *session >= TEST_BIT)
    }
}

/// Why a released session produced no transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechFailure {
    /// The captured audio was empty or digital silence.
    Silent,
    TooShort,
    Recorder,
    NoMicrophone,
    /// Transcription itself failed.
    Transcription,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechEffect {
    Start { session: u64 },
    Stop { session: u64, transcribe: bool },
    Interim { session: u64, text: Text },
    Speech { session: u64, text: Text },
    Failed { session: u64, reason: SpeechFailure },
}

#[must_use]
pub fn speech_step(mut state: SpeechState, input: SpeechInput) -> (SpeechState, Vec<SpeechEffect>) {
    let mut effects = Vec::new();
    match input {
        SpeechInput::Press => {
            if !state.held {
                state.held = true;
                state.pending = None;
                state.tapped = None;
                if state.available
                    && let Some(session) = state.allocate()
                {
                    state.recording = Some(session);
                    effects.push(SpeechEffect::Start { session });
                }
            }
        }
        SpeechInput::Release => {
            state.held = false;
            if let Some(session) = state.recording.take() {
                state.pending = Some(session);
                effects.push(SpeechEffect::Stop {
                    session,
                    transcribe: true,
                });
            }
        }
        SpeechInput::Tap => {
            state.held = false;
            state.tapped = state.recording.or(state.tapped);
            effects.extend(discard_recording(&mut state));
        }
        SpeechInput::Cancel | SpeechInput::Disconnected | SpeechInput::Unavailable => {
            if input == SpeechInput::Unavailable {
                state.available = false;
            }
            if input == SpeechInput::Disconnected {
                state.held = false;
            }
            state.pending = None;
            state.tapped = None;
            effects.extend(discard_recording(&mut state));
        }
        SpeechInput::Available => state.available = true,
        SpeechInput::Interim { session, text } => {
            if state.recording == Some(session) {
                effects.push(SpeechEffect::Interim { session, text });
            }
        }
        SpeechInput::Transcript { .. } | SpeechInput::Failed { .. } => {
            if let Some(effect) = final_effect(&mut state, input) {
                effects.push(effect);
            }
        }
    }
    (state, effects)
}

fn discard_recording(state: &mut SpeechState) -> Option<SpeechEffect> {
    state.recording.take().map(|session| SpeechEffect::Stop {
        session,
        transcribe: false,
    })
}

fn final_effect(state: &mut SpeechState, input: SpeechInput) -> Option<SpeechEffect> {
    let (session, effect) = match input {
        SpeechInput::Transcript { session, text } => (session, SpeechEffect::Speech { session, text }),
        SpeechInput::Failed { session, reason } => (session, SpeechEffect::Failed { session, reason }),
        SpeechInput::Press
        | SpeechInput::Release
        | SpeechInput::Tap
        | SpeechInput::Cancel
        | SpeechInput::Disconnected
        | SpeechInput::Unavailable
        | SpeechInput::Available
        | SpeechInput::Interim { .. } => return None,
    };
    let too_short = matches!(
        effect,
        SpeechEffect::Failed {
            reason: SpeechFailure::TooShort,
            ..
        }
    );
    let waiting = if too_short {
        &mut state.tapped
    } else {
        &mut state.pending
    };
    waiting.take_if(|waiting| *waiting == session).map(|_| effect)
}

pub mod resolver;
