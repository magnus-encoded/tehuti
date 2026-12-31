use super::{Await, Effect, Input, Overlay, State, Task, open_overlays, resume, run_tasks};
use tehuti_protocol::{Action, Event, Text};

pub trait SpeechContext {
    fn speech_state(&self) -> State;

    fn speech_plugin(&self, _event: &Event) -> Option<String> {
        None
    }
}

impl SpeechContext for crate::State {
    fn speech_state(&self) -> State {
        State::new(self.clone())
    }
}

impl SpeechContext for State {
    fn speech_state(&self) -> Self {
        self.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeechPreview {
    Runs(SpeechCommand),
    Types,
    Plugin(String),
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechCommand {
    pub label: String,
    effects: Vec<Effect>,
}

#[must_use]
pub fn preview_speech(context: &impl SpeechContext, phrase: &str) -> SpeechPreview {
    let Ok(text) = Text::new(phrase.into()) else {
        return SpeechPreview::Nothing;
    };
    let event = Event::Speech { text };
    let mut state = context.speech_state();
    state.frames.clear();
    if state.settings.test_speech.take().is_some() {
        state.settings.open = false;
        state.launcher = None;
        state.overlay_stack = open_overlays(&state);
    }
    let before = open_overlays(&state);
    let (mut state, mut effects) = run_tasks(state, vec![Task::Controller(event)], Vec::new());
    if let Some(Await::PluginActive(query)) = state.frames.last().and_then(|frame| frame.awaiting.as_ref()) {
        let owner = context.speech_plugin(query);
        effects.clear();
        resume(&mut state, Input::PluginActive(owner.is_some()), &mut effects);
        if let Some(Await::PluginRequest { route, .. }) =
            state.frames.last().and_then(|frame| frame.awaiting.as_ref())
        {
            if *route && let Some(name) = owner {
                return SpeechPreview::Plugin(name);
            }
            effects.clear();
            resume(&mut state, Input::PluginRequest(None), &mut effects);
            effects.retain(|effect| !matches!(effect, Effect::SpeechRouted { .. }));
        }
    }
    outcome(&state, &before, effects)
}

fn outcome(state: &State, before: &[Overlay], mut effects: Vec<Effect>) -> SpeechPreview {
    let label = if let Some(request) = &state.core.confirmation {
        effects.push(Effect::Apply(request.action.clone()));
        format!("Confirm {}", request.label)
    } else if before.contains(&Overlay::Settings) && !state.settings.open {
        "Close settings".into()
    } else if state.settings.open && !before.contains(&Overlay::Settings) {
        if state.settings.test_speech.is_some() {
            "Test speech".into()
        } else {
            match state.settings.page {
                super::Page::Categories => "Settings".into(),
                super::Page::Updates => format!("Updates {:?}", state.settings.updates.row),
                super::Page::Display => "Display".into(),
                super::Page::Input => "Input".into(),
                super::Page::Wallpaper => "Wallpaper".into(),
            }
        }
    } else if state.keyboard.is_open() && !before.contains(&Overlay::Keyboard) {
        "Keyboard".into()
    } else if state.command_overlay.is_some() && !before.contains(&Overlay::CommandOverlay) {
        crate::command_overlay::VOICE_PHRASE.into()
    } else if let Some(gauge) = &state.adjuster
        && !before.contains(&Overlay::Adjuster)
    {
        gauge.name().into()
    } else if let Some(effect) = effects.first() {
        if matches!(effect, Effect::Apply(Action::Notice { text }) if text.as_str() == crate::NO_MAPPING_NOTICE)
            || matches!(effect, Effect::PasswordSpeechIgnored)
        {
            return SpeechPreview::Nothing;
        }
        if matches!(effect, Effect::Apply(Action::Text { .. })) {
            return SpeechPreview::Types;
        }
        effect_label(effect)
    } else if state.keyboard.is_open() {
        return SpeechPreview::Types;
    } else {
        return SpeechPreview::Nothing;
    };
    SpeechPreview::Runs(SpeechCommand {
        label: label.chars().take(64).collect(),
        effects,
    })
}

fn effect_label(effect: &Effect) -> String {
    if let Effect::Apply(action) = effect {
        return crate::ticker::action_text(action);
    }
    if let Effect::RunMenuCommand(command) = effect {
        return command.label().into();
    }
    if let Effect::ShowInfo(item) = effect {
        return item.voice_name().into();
    }
    if let Effect::Playback(goal) = effect {
        return goal.entry().primary.into();
    }
    if let Effect::OpenLauncher(request) = effect {
        return format!("{:?} {}", request.kind, request.query);
    }
    format!("{effect:?}")
}
