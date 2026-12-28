//! Built-in sound speech routing and Guide chord steps.

use super::{ButtonState, Effect, Event, State};
use crate::ownership::{Owner, Why, owner};
use crate::sound::{AudioOutput, SoundCommand, SoundStep};

/// Handles a spoken sound destination ("mute", "unmute", "microphone mute", "microphone on", "speaker <name>").
pub(super) fn sound_phrase(
    state: &mut State,
    event: &Event,
    dictation: bool,
    effects: &mut Vec<Effect>,
) -> bool {
    let Event::Speech { text } = event else {
        return false;
    };
    let Some(command) = SoundCommand::parse(text.as_str()) else {
        return false;
    };
    if !dictation
        && state
            .launcher
            .as_ref()
            .is_some_and(|launcher| launcher.list().is_open())
    {
        state.launcher = None;
    }
    if dictation
        || state.keyboard.password_field_active()
        || state.settings.open
        || (state.choice_list_open()
            && !(matches!(state.audio_choice, Some(OutputChoice::Ready(_)))
                && matches!(command, SoundCommand::SelectOutput(_))))
        || state.core.menu().is_some()
    {
        return false;
    }
    effects.push(match command {
        SoundCommand::ChooseOutput => {
            state.audio_choice = Some(OutputChoice::Loading);
            Effect::ListAudioOutputs
        }
        SoundCommand::SetMute(muted) => Effect::SetMute(muted),
        SoundCommand::SetMicrophoneMute(muted) => Effect::SetMicrophoneMute(muted),
        SoundCommand::SelectOutput(query) => {
            if matches!(state.audio_choice, Some(OutputChoice::Ready(_))) {
                state.audio_choice = Some(OutputChoice::Applying);
            }
            Effect::SelectAudioOutput(query)
        }
    });
    true
}

pub(super) fn sound_chord(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let Event::Button { name, state: button } = event else {
        return false;
    };
    if state.choice_list_open() && *button == ButtonState::Pressed {
        return false;
    }
    let mut view = state.core.ownership_view(false);
    view.passthrough = super::pad_passed_through(state);
    view.held_buttons.clone_from(&state.passthrough_buttons);
    if owner(&view, *name, (*button).into()) != Owner::Tehuti(Why::GuideFaceChord) {
        return false;
    }
    let fresh = *button == ButtonState::Pressed && !state.core.in_chord(*name);
    if let Some(actions) = crate::escape_chord(&mut state.core, event) {
        effects.extend(actions.into_iter().map(Effect::Apply));
    }
    if fresh && crate::guide_preview::is_capture_button(*name) {
        super::open_capture_choice(state, effects);
    } else if fresh && let Some(step) = SoundStep::from_chord_button(*name) {
        effects.push(match step {
            SoundStep::ToggleMute => Effect::ToggleMute,
            SoundStep::ToggleMicrophoneMute => Effect::ToggleMicrophoneMute,
            SoundStep::ChooseOutput => {
                state.audio_choice = Some(OutputChoice::Loading);
                Effect::ListAudioOutputs
            }
        });
    } else {
        return true;
    }
    if let Some(frame) = state.frames.last_mut() {
        frame.guide_chord = Some((*name, true));
    }
    true
}

/// Applies the audio worker's mute state reply to the bar.
pub(super) fn apply_mute(state: &mut State, muted: Option<bool>) {
    match muted {
        Some(muted) => state.core.bar_mut().set_muted(muted),
        None => state.core.bar_mut().sound_feedback("Sound unavailable", true),
    }
}

/// Applies the audio worker's microphone mute state reply to the bar.
pub(super) fn apply_microphone_mute(state: &mut State, muted: Option<bool>) {
    match muted {
        Some(muted) => state.core.bar_mut().set_mic_muted(muted),
        None => state.core.bar_mut().sound_feedback("Sound unavailable", true),
    }
}

/// Applies the audio worker's output selection reply to the bar.
pub(super) fn apply_output_selected(state: &mut State, result: Result<AudioOutput, String>) {
    if matches!(state.audio_choice, Some(OutputChoice::Applying)) {
        if let Some(choice) = &mut state.choice {
            choice.cancel();
        }
        state.audio_choice = None;
    }
    match result {
        Ok(output) => state.core.bar_mut().sound_feedback(&output.signpost(), false),
        Err(reason) => state.core.bar_mut().sound_feedback(&reason, true),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OutputChoice {
    Loading,
    Ready(Vec<AudioOutput>),
    Applying,
}

pub(super) fn output_choices(
    mut state: State,
    result: Result<Vec<AudioOutput>, String>,
) -> (State, Vec<Effect>) {
    if !matches!(state.audio_choice, Some(OutputChoice::Loading)) {
        return (state, Vec::new());
    }
    state.audio_choice = None;
    let outputs = match result {
        Ok(outputs) if outputs.len() > 1 => outputs,
        Ok(outputs) => {
            let notice = if outputs.is_empty() {
                "No audio output"
            } else {
                "Only one audio output"
            };
            state.core.bar_mut().sound_feedback(notice, false);
            return (state, Vec::new());
        }
        Err(_) => {
            state.core.bar_mut().sound_feedback("Sound unavailable", true);
            return (state, Vec::new());
        }
    };
    let entries = outputs
        .iter()
        .map(|output| {
            let entry = crate::choice::Entry::new(&output.name).with_symbol("\u{1f50a}");
            if output.default {
                entry.with_state("Current")
            } else {
                entry
            }
        })
        .collect();
    let (mut state, effects) =
        super::open_choice(state, crate::choice::Choice::new("Speaker", entries).named());
    state.audio_choice = Some(OutputChoice::Ready(outputs));
    (state, effects)
}

pub(super) fn output_answer(
    state: &mut State,
    before: Option<crate::choice::Open>,
    effects: &mut Vec<Effect>,
) {
    let Some(OutputChoice::Ready(outputs)) = &state.audio_choice else {
        return;
    };
    match state.choice.as_ref().map(crate::choice::Open::outcome) {
        Some(crate::choice::Outcome::Picked(index)) => {
            if let Some(output) = outputs.get(index) {
                effects.push(Effect::SelectAudioOutputId(output.node_id));
                state.choice = before;
                state.audio_choice = Some(OutputChoice::Applying);
            }
        }
        Some(crate::choice::Outcome::Cancelled | crate::choice::Outcome::Expired) => {
            state.audio_choice = None;
        }
        Some(crate::choice::Outcome::Pending) | None => {}
    }
}
