//! Guide chords appear after a continuous hold; the release window accepts chords even after an unseen tap.

use core::time::Duration;

use tehuti_protocol::ButtonName;

use crate::sound::SoundStep;

/// How long after Guide comes up the preview still takes a face button.
pub const GUIDE_PREVIEW_WINDOW: Duration = Duration::from_millis(4000);

/// Continuous Guide hold required before drawing the chords.
pub const GUIDE_PREVIEW_HOLD: Duration = Duration::from_millis(400);

/// The face buttons in diamond order: North on top, then East, South and West clockwise.
pub const FACE_BUTTONS: [ButtonName; 4] = [
    ButtonName::North,
    ButtonName::East,
    ButtonName::South,
    ButtonName::West,
];

/// Whether `button` is one of the four face buttons.
#[must_use]
pub const fn is_face_button(button: ButtonName) -> bool {
    matches!(
        button,
        ButtonName::North | ButtonName::East | ButtonName::South | ButtonName::West
    )
}

/// What a filled slot runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChordAction {
    Sound(SoundStep),
}

/// The symbol drawn in a slot; the renderer picks the glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChordSymbol {
    Speaker,
    SpeakerMuted,
    Microphone,
    MicrophoneMuted,
    NextSpeaker,
}

/// One filled slot of a chord set: the action, its symbol with live state applied, and a short label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChordSlot {
    pub action: ChordAction,
    pub symbol: ChordSymbol,
    pub label: &'static str,
}

/// A modifier and what each face button does with it, in `FACE_BUTTONS` order; an empty slot renders dim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChordSet {
    pub modifier: ButtonName,
    pub slots: [Option<ChordSlot>; 4],
}

impl ChordSet {
    /// The built-in Guide chords, with the speaker and microphone symbols showing their live mute state.
    #[must_use]
    pub fn guide(muted: bool, mic_muted: bool) -> Self {
        Self {
            modifier: ButtonName::Guide,
            slots: FACE_BUTTONS.map(|button| {
                SoundStep::from_chord_button(button).map(|step| sound_slot(step, muted, mic_muted))
            }),
        }
    }

    /// The slot `button` fills, if it is a face button with an action.
    #[must_use]
    pub fn slot(&self, button: ButtonName) -> Option<&ChordSlot> {
        FACE_BUTTONS
            .iter()
            .zip(&self.slots)
            .find_map(|(face, slot)| (*face == button).then_some(slot.as_ref()).flatten())
    }
}

const fn sound_slot(step: SoundStep, muted: bool, mic_muted: bool) -> ChordSlot {
    let (symbol, label) = match step {
        SoundStep::ToggleMute if muted => (ChordSymbol::SpeakerMuted, "Unmute"),
        SoundStep::ToggleMute => (ChordSymbol::Speaker, "Mute"),
        SoundStep::ToggleMicrophoneMute if mic_muted => (ChordSymbol::MicrophoneMuted, "Mic on"),
        SoundStep::ToggleMicrophoneMute => (ChordSymbol::Microphone, "Mic mute"),
        SoundStep::NextOutput => (ChordSymbol::NextSpeaker, "Next speaker"),
    };
    ChordSlot {
        action: ChordAction::Sound(step),
        symbol,
        label,
    }
}

/// Where the preview is in its life: up while Guide is held, then counting down its window after release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preview {
    /// Guide is down.
    Held,
    /// Guide is down, but the artwork is still waiting for the hold threshold.
    Pending { elapsed: Duration },
    /// Guide is up; the face buttons still belong to the preview until `remaining` runs out.
    Window {
        remaining: Duration,
        visible: bool,
        /// The release was a Guide tap that switched the level, so a pick switches it back.
        level_switched: bool,
    },
}

impl Preview {
    /// Guide came up: start the window.
    #[must_use]
    pub const fn released(level_switched: bool) -> Self {
        Self::Window {
            remaining: GUIDE_PREVIEW_WINDOW,
            visible: false,
            level_switched,
        }
    }

    /// Advances the window; `None` once it runs out.
    #[must_use]
    pub const fn ticked(self, elapsed: Duration) -> Option<Self> {
        match self {
            Self::Held => Some(Self::Held),
            Self::Pending { elapsed: held } => {
                let held = held.saturating_add(elapsed);
                Some(if held.as_millis() >= GUIDE_PREVIEW_HOLD.as_millis() {
                    Self::Held
                } else {
                    Self::Pending { elapsed: held }
                })
            }
            Self::Window {
                remaining,
                visible,
                level_switched,
            } => match remaining.checked_sub(elapsed) {
                Some(left) if !left.is_zero() => Some(Self::Window {
                    remaining: left,
                    visible,
                    level_switched,
                }),
                _ => None,
            },
        }
    }

    /// Whether the continuous hold has made the artwork visible.
    #[must_use]
    pub const fn visible(self) -> bool {
        match self {
            Self::Held => true,
            Self::Pending { .. } => false,
            Self::Window { visible, .. } => visible,
        }
    }

    /// Keeps the artwork visible after a hold, while a tap's window stays hidden.
    #[must_use]
    pub const fn release(self, level_switched: bool) -> Self {
        Self::Window {
            remaining: GUIDE_PREVIEW_WINDOW,
            visible: self.visible(),
            level_switched,
        }
    }

    /// Whether Guide is already up and the window is counting down.
    #[must_use]
    pub const fn in_window(self) -> bool {
        matches!(self, Self::Window { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guide_set_puts_mute_west_mic_north_next_speaker_east_and_leaves_south_empty() {
        let set = ChordSet::guide(false, false);
        assert_eq!(set.modifier, ButtonName::Guide);
        assert_eq!(set.slot(ButtonName::West).map(|slot| slot.label), Some("Mute"));
        assert_eq!(
            set.slot(ButtonName::North).map(|slot| slot.label),
            Some("Mic mute")
        );
        assert_eq!(
            set.slot(ButtonName::East).map(|slot| slot.label),
            Some("Next speaker")
        );
        assert_eq!(set.slot(ButtonName::South), None);
    }

    #[test]
    fn muted_state_shows_the_muted_symbols() {
        let set = ChordSet::guide(true, true);
        assert_eq!(
            set.slot(ButtonName::West).map(|slot| slot.symbol),
            Some(ChordSymbol::SpeakerMuted)
        );
        assert_eq!(
            set.slot(ButtonName::North).map(|slot| slot.symbol),
            Some(ChordSymbol::MicrophoneMuted)
        );
    }

    #[test]
    fn the_window_runs_out_after_its_length_and_not_before() {
        let window = Preview::released(false);
        let almost = window.ticked(Duration::from_millis(3999));
        assert!(almost.is_some_and(Preview::in_window));
        assert_eq!(window.ticked(Duration::from_millis(4000)), None);
    }

    #[test]
    fn a_held_preview_never_runs_out() {
        assert_eq!(Preview::Held.ticked(Duration::from_secs(60)), Some(Preview::Held));
    }
}
