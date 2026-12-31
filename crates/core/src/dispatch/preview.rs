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
    match route(context, phrase) {
        Ok((state, before, effects)) => outcome(&state, &before, effects),
        Err(preview) => preview,
    }
}

fn route(
    context: &impl SpeechContext,
    phrase: &str,
) -> Result<(State, Vec<Overlay>, Vec<Effect>), SpeechPreview> {
    let Ok(text) = Text::new(phrase.into()) else {
        return Err(SpeechPreview::Nothing);
    };
    let event = Event::Speech { text };
    let mut state = context.speech_state();
    state.frames.clear();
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
                return Err(SpeechPreview::Plugin(name));
            }
            effects.clear();
            resume(&mut state, Input::PluginRequest(None), &mut effects);
            effects.retain(|effect| !matches!(effect, Effect::SpeechRouted { .. }));
        }
    }
    Ok((state, before, effects))
}

#[must_use]
pub fn context_phrase_runs(phrase: &str) -> bool {
    let escaped: String = phrase
        .chars()
        .flat_map(|character| match character {
            '"' => vec!['\\', '"'],
            '\\' => vec!['\\', '\\'],
            control if control.is_control() => format!("\\u{:04x}", u32::from(control)).chars().collect(),
            other => vec![other],
        })
        .collect();
    let sample = TEMPLATES.iter().find_map(|(suffix, slot, value)| {
        phrase
            .strip_suffix(suffix)
            .map(|prefix| (format!("{prefix}{value}"), *slot))
    });
    let (spoken, mapped) = sample.map_or_else(
        || (phrase.to_owned(), "key = 'enter'".to_owned()),
        |(spoken, slot)| (spoken, format!("text = 'probe {slot}'")),
    );
    let Ok(mut context) = tehuti_protocol::parse_context(&format!(
        "app_id = 'probe'\n[buttons]\n[speech]\n\"{escaped}\" = {{ {mapped} }}"
    )) else {
        return true;
    };
    context.set_projects(vec![("sample".into(), "/sample".into())]);
    let Some(action) = context.speech_action(&spoken) else {
        return true;
    };
    let (mut core, _) = crate::step(
        crate::State::with_contexts(vec![context]),
        &Event::Focus {
            app_id: Some("probe".into()),
            title: String::new(),
        },
    );
    core.set_window_focused(true);
    let desktop = State::new(core);
    route(&desktop, &spoken).is_ok_and(|(_, _, effects)| effects.contains(&Effect::Apply(action)))
}

const TEMPLATES: [(&str, &str, &str); 3] = [
    ("<name>", "{name}", "sample"),
    ("<project>", "{project}", "sample"),
    ("<number>", "{number}", "5"),
];

fn outcome(state: &State, before: &[Overlay], mut effects: Vec<Effect>) -> SpeechPreview {
    let label = if let Some(request) = &state.core.confirmation {
        effects.push(Effect::Apply(request.action.clone()));
        format!("Confirm {}", request.label)
    } else if before.contains(&Overlay::Settings) && !state.settings.open {
        "Close settings".into()
    } else if state.settings.open && !before.contains(&Overlay::Settings) {
        match state.settings.page {
            super::Page::Categories => "Settings".into(),
            super::Page::Updates => format!("Updates {:?}", state.settings.updates.row),
            super::Page::Display => "Display".into(),
            super::Page::Input => "Input".into(),
            super::Page::Wallpaper => "Wallpaper".into(),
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
