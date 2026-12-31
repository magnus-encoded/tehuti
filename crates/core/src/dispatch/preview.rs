use super::{Await, Effect, Input, Overlay, State, Task, open_overlays, resume, run, run_tasks};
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeechOutcome {
    Ran(SpeechCommand),
    Typed,
    Plugin { plugin: usize },
    Unmatched { typed: bool },
    NoEffect,
    Ignored,
}

#[must_use]
pub fn preview_speech(context: &impl SpeechContext, phrase: &str) -> SpeechPreview {
    match routed(context, phrase) {
        Ok((state, effects)) => match settled(&effects) {
            Some(SpeechOutcome::Ran(_))
                if matches!(effects.first(), Some(Effect::Apply(Action::Text { .. }))) =>
            {
                SpeechPreview::Types
            }
            Some(SpeechOutcome::Ran(command)) => SpeechPreview::Runs(command),
            Some(SpeechOutcome::Typed) if effects.contains(&Effect::PasswordSpeechIgnored) => {
                SpeechPreview::Nothing
            }
            Some(SpeechOutcome::Typed) => SpeechPreview::Types,
            Some(SpeechOutcome::Plugin { plugin }) => SpeechPreview::Plugin(format!("plugin {plugin}")),
            Some(SpeechOutcome::Unmatched { typed: true }) => SpeechPreview::Types,
            Some(
                SpeechOutcome::Unmatched { typed: false } | SpeechOutcome::NoEffect | SpeechOutcome::Ignored,
            )
            | None => SpeechPreview::Nothing,
        },
        Err(preview) => preview,
    }
}

fn settled(effects: &[Effect]) -> Option<SpeechOutcome> {
    effects.iter().find_map(|effect| {
        if let Effect::SpeechRouted { outcome, .. } = effect {
            Some(outcome.clone())
        } else {
            None
        }
    })
}

pub(super) fn falls_through(state: &State, phrase: &str) -> bool {
    !phrase.trim().is_empty()
        && routed(state, phrase)
            .is_ok_and(|(_, effects)| matches!(settled(&effects), Some(SpeechOutcome::Unmatched { .. })))
}

fn default_typing(state: &State, phrase: &str, effects: &[Effect]) -> bool {
    let Some(Effect::Apply(action @ Action::Text { .. })) = effects.first() else {
        return false;
    };
    let focused = crate::focused_context(&state.core);
    let global = crate::global_context(&state.core);
    crate::mapped_speech_match(focused, global, phrase).is_none()
        && [focused, global]
            .into_iter()
            .flatten()
            .any(|context| context.unmatched_speech_action(phrase).as_ref() == Some(action))
}

fn routed(context: &impl SpeechContext, phrase: &str) -> Result<(State, Vec<Effect>), SpeechPreview> {
    let Ok(text) = Text::new(phrase.into()) else {
        return Err(SpeechPreview::Nothing);
    };
    let event = Event::Speech { text };
    let mut state = context.speech_state();
    state.frames.clear();
    if state.settings.test_speech.take().is_some() {
        state.settings.open = false;
        state.launcher = None;
        state.overlay_stack = open_overlays(&state);
    }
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
        }
        (state, effects) = run(state, effects);
    }
    Ok((state, effects))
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
        return false;
    };
    context.set_projects(vec![("sample".into(), "/sample".into())]);
    let Some(action) = context.speech_action(&spoken) else {
        return false;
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
    routed(&desktop, &spoken).is_ok_and(|(_, effects)| effects.contains(&Effect::Apply(action)))
}

const TEMPLATES: [(&str, &str, &str); 3] = [
    ("<name>", "{name}", "sample"),
    ("<project>", "{project}", "sample"),
    ("<number>", "{number}", "5"),
];

pub(super) fn outcome(
    state: &State,
    before: &[Overlay],
    ignored: bool,
    phrase: &str,
    mut effects: Vec<Effect>,
) -> SpeechOutcome {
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
        {
            return SpeechOutcome::Unmatched { typed: false };
        }
        if default_typing(state, phrase, &effects) {
            return SpeechOutcome::Unmatched { typed: true };
        }
        if matches!(effect, Effect::PasswordSpeechIgnored) {
            return SpeechOutcome::Typed;
        }
        effect_label(effect)
    } else if ignored {
        return SpeechOutcome::Ignored;
    } else if state.keyboard.is_open() {
        return SpeechOutcome::Typed;
    } else {
        return SpeechOutcome::NoEffect;
    };
    SpeechOutcome::Ran(SpeechCommand {
        label: label.chars().take(64).collect(),
        effects,
    })
}

pub(super) fn fallback_outcome(state: &State, phrase: &str, effects: Vec<Effect>) -> SpeechOutcome {
    let Some(first) = effects.first() else {
        return SpeechOutcome::NoEffect;
    };
    if matches!(first, Effect::Apply(Action::Notice { text }) if text.as_str() == crate::NO_MAPPING_NOTICE) {
        return SpeechOutcome::Unmatched { typed: false };
    }
    if default_typing(state, phrase, &effects) {
        return SpeechOutcome::Unmatched { typed: true };
    }
    SpeechOutcome::Ran(SpeechCommand {
        label: effect_label(first).chars().take(64).collect(),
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
    if matches!(effect, Effect::SaveDestination { .. }) {
        return "Save destination".into();
    }
    if let Effect::OpenLauncher(request) = effect {
        return format!("{:?} {}", request.kind, request.query);
    }
    format!("{effect:?}")
}
