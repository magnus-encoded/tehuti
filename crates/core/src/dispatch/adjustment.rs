//! Named adjustment entry points and controller ownership.

use super::update_sticks;
use super::{ButtonState, Effect, Event, State, Sticks};
use crate::adjuster::{
    BRIGHTNESS_MIN, BrightnessPhrase, ControlAction, Gauge, PendingRead, SizeAxis, brightness_unit_name,
    clamp_brightness, parse_brightness_phrase,
};

fn brightness_phrase(state: &mut State, text: &str, effects: &mut Vec<Effect>) -> bool {
    let Some(command) = parse_brightness_phrase(text) else {
        return false;
    };
    match command {
        BrightnessPhrase::Open => {
            if state.adjuster.is_none() && !state.pending_read.is_pending() {
                state.pending_read = PendingRead::Brightness;
                state.core.clear_bar_waiting();
                effects.push(Effect::ReadBrightness);
            }
        }
        BrightnessPhrase::Set(level) => {
            if let Some(gauge) = &mut state.adjuster {
                if gauge.is_brightness() {
                    let _changed = gauge.set_value(i32::from(level));
                    effects.push(Effect::SetBrightness(level));
                }
            } else if !state.pending_read.is_pending() {
                state.core.bar_result(&brightness_unit_name(level));
                effects.push(Effect::SetBrightness(level));
            }
        }
    }
    true
}

fn unique_adjuster<'a>(state: &'a State, phrase: &str) -> Option<(usize, &'a tehuti_protocol::Adjuster)> {
    let mut matches = state.adjusters.iter().filter(|(_, spec)| spec.name() == phrase);
    let (plugin, spec) = matches.next()?;
    matches.next().is_none().then_some((*plugin, spec))
}

fn open_named_adjuster(state: &mut State, phrase: &str, effects: &mut Vec<Effect>) -> bool {
    if crate::phrases::STACK.matches(phrase) {
        if state.adjuster.is_none() && !state.pending_read.is_pending() {
            state.core.clear_bar_waiting();
            state.adjuster = Some(Gauge::stack());
            seed_stick(state);
        }
        return true;
    }
    if crate::phrases::ZOOM.matches(phrase) {
        if state.adjuster.is_none() && !state.pending_read.is_pending() {
            state.core.clear_bar_waiting();
            if state.core.focused_zoom().is_some() {
                state.adjuster = Some(Gauge::zoom());
            } else if let Ok(text) = tehuti_protocol::Text::new("ZOOM NOT SUPPORTED".into()) {
                effects.push(Effect::Apply(tehuti_protocol::Action::Notice { text }));
            }
        }
        return true;
    }
    if crate::phrases::VOLUME.matches(phrase) {
        if state.adjuster.is_none() && !state.pending_read.is_pending() {
            state.pending_read = PendingRead::Volume;
            state.core.clear_bar_waiting();
            effects.push(Effect::ReadVolume);
        }
        return true;
    }
    for axis in [SizeAxis::Width, SizeAxis::Height] {
        if axis.entry().matches(phrase) {
            if state.adjuster.is_none() && !state.pending_read.is_pending() {
                state.pending_read = PendingRead::Size(axis);
                state.core.clear_bar_waiting();
                effects.push(Effect::ReadWindowSize(axis));
            }
            return true;
        }
    }
    if let Some((plugin, spec)) = unique_adjuster(state, phrase)
        && state.adjuster.is_none()
        && !state.pending_read.is_pending()
    {
        let gauge = Gauge::plugin(
            spec.name().into(),
            spec.minimum(),
            spec.maximum(),
            spec.value(),
            plugin,
        );
        state.core.clear_bar_waiting();
        state.adjuster = Some(gauge);
        seed_stick(state);
        return true;
    }
    false
}

pub(super) fn adjuster_phrase(
    state: &mut State,
    event: &Event,
    dictation: bool,
    effects: &mut Vec<Effect>,
) -> bool {
    if !dictation
        && let Event::Speech { text } = event
        && is_adjuster_phrase(state, text.as_str())
        && state
            .launcher
            .as_ref()
            .is_some_and(|launcher| launcher.list().is_open())
    {
        // An adjuster phrase opens its gauge rather than searching the launcher.
        state.launcher = None;
    }
    if !dictation
        && !state.keyboard.password_field_active()
        && !state.settings.open
        && !state.choice_list_open()
        && state.core.menu().is_none()
        && let Event::Speech { text } = event
    {
        if brightness_phrase(state, text.as_str(), effects) {
            return true;
        }
        let phrase = tehuti_protocol::normalize_phrase(text.as_str());
        return open_named_adjuster(state, &phrase, effects);
    }
    false
}

pub(super) fn adjuster_input(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let family = state.core.pad_family();
    let confirm = family.button(crate::pad::Role::Confirm);
    let back = family.button(crate::pad::Role::Back);
    if state.pending_read.is_pending() {
        if let Event::Button {
            name,
            state: ButtonState::Pressed,
        } = event
        {
            state.adjuster_buttons.push(*name);
            if *name == confirm || *name == back {
                state.pending_read = PendingRead::Idle;
            }
        }
        return matches!(event, Event::Button { .. } | Event::Speech { .. });
    }
    let Some(gauge) = &mut state.adjuster else {
        return false;
    };
    if let Event::Button { name, state: button } = event {
        if *button == ButtonState::Pressed {
            state.adjuster_buttons.push(*name);
            adjuster_press(state, *name, family, effects);
        } else {
            gauge.release_button(*name);
        }
        return true;
    }
    matches!(event, Event::Speech { .. })
}

fn adjuster_press(
    state: &mut State,
    name: tehuti_protocol::ButtonName,
    family: crate::pad::PadFamily,
    effects: &mut Vec<Effect>,
) {
    let zoom = state.core.focused_zoom();
    let Some(gauge) = &mut state.adjuster else {
        return;
    };
    let control = gauge.button_control(name, family, zoom);
    if gauge.is_stack() {
        if let Some(command) = gauge.stack_button(name) {
            effects.push(Effect::LayoutCommand(command));
        } else if matches!(control, Some(ControlAction::Leave | ControlAction::Accept)) {
            state.adjuster = None;
        }
        return;
    }
    let delta = match control {
        Some(ControlAction::Value(delta)) => delta,
        _ => 0,
    };
    if gauge.is_zoom() {
        if delta != 0 {
            if let Some(action) = gauge.press_zoom_step(name, delta, zoom) {
                effects.push(Effect::Apply(action));
            }
        } else if matches!(control, Some(ControlAction::Leave | ControlAction::Accept)) {
            state.adjuster = None;
        }
        return;
    }
    if delta != 0 {
        if gauge.press_step(name, delta) {
            effects.extend(adjuster_effect(gauge, false));
        }
    } else if matches!(control, Some(ControlAction::Leave)) {
        gauge.revert();
        effects.extend(adjuster_effect(gauge, true));
        state.adjuster = None;
    } else if matches!(control, Some(ControlAction::Accept)) {
        let label = gauge.is_brightness().then(|| gauge.unit_label());
        effects.extend(adjuster_effect(gauge, true));
        remember_adjuster(state);
        state.adjuster = None;
        if let Some(label) = label {
            state.core.bar_result(&label);
        }
    }
}

pub(super) fn adjuster_effect(gauge: &Gauge, finished: bool) -> Option<Effect> {
    if gauge.is_stack() || gauge.is_zoom() {
        return None;
    }
    if let Some((axis, millionths)) = gauge.fraction() {
        return Some(Effect::SetWindowSize { axis, millionths });
    }
    if gauge.is_brightness() {
        let level = u8::try_from(gauge.value()).unwrap_or(BRIGHTNESS_MIN);
        return Some(Effect::SetBrightness(clamp_brightness(level)));
    }
    Some(gauge.plugin_id().map_or_else(
        || Effect::SetVolume(u8::try_from(gauge.value()).unwrap_or_default()),
        |plugin| Effect::AdjusterValue {
            plugin,
            name: gauge.name.clone(),
            value: gauge.value(),
            finished,
        },
    ))
}

pub(super) fn remember_adjuster(state: &mut State) {
    if let Some(gauge) = &state.adjuster
        && let Some((_, spec)) = state
            .adjusters
            .iter_mut()
            .find(|(plugin, spec)| Some(*plugin) == gauge.plugin_id() && spec.name() == gauge.name)
    {
        spec.set_value(gauge.value());
    }
}

pub(super) fn is_adjuster_phrase(state: &State, text: &str) -> bool {
    if parse_brightness_phrase(text).is_some() {
        return true;
    }
    let phrase = tehuti_protocol::normalize_phrase(text);
    crate::phrases::STACK.matches(&phrase)
        || crate::phrases::VOLUME.matches(&phrase)
        || (crate::phrases::ZOOM.matches(&phrase) && state.core.focused_zoom().is_some())
        || SizeAxis::Width.entry().matches(&phrase)
        || SizeAxis::Height.entry().matches(&phrase)
        || unique_adjuster(state, &phrase).is_some()
}

/// Starts a freshly opened gauge from the stick already held.
pub(super) fn seed_stick(state: &mut State) {
    if let Some(gauge) = &mut state.adjuster {
        gauge.sticks(state.adjuster_stick);
    }
}

pub(super) fn adjuster_sticks(state: &mut State, sticks: Sticks, effects: &mut Vec<Effect>) {
    state.adjuster_stick = sticks.left.1;
    if state.pending_read.is_pending() {
        return;
    }
    if let Some(gauge) = &mut state.adjuster {
        if gauge.is_stack() {
            for step in gauge
                .stack_sticks(sticks.left, sticks.right)
                .into_iter()
                .flatten()
            {
                effects.push(Effect::LayoutCommand(step));
            }
        } else {
            gauge.sticks(sticks.left.1);
        }
    } else {
        update_sticks(state, sticks);
    }
}
