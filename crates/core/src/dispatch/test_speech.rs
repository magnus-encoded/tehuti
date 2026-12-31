use super::{Effect, Settings, State, Task, open_overlays};
use crate::overlay::Overlay;
use crate::pad::Role;
use crate::speech::{SpeechEffect, SpeechInput};
use crate::ticker::Piece;
use core::time::Duration;
use tehuti_protocol::{ButtonName, ButtonState, Event};

pub const TEST_SAMPLES: [&str; 6] = [
    "en-screenshot",
    "en-pop-the-hood",
    "en-close-tab",
    "en-sentence-0",
    "noise",
    "silence",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuideStep {
    Play,
    Speak,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Capture {
    Sample(Duration),
    Voice,
    Submitted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Take {
    session: u64,
    capture: Capture,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestSpeech {
    pub selected: usize,
    pub guide: Option<GuideStep>,
    pub result: Option<SpeechInput>,
    pub interim: String,
    take: Option<Take>,
    held: Vec<ButtonName>,
    pressed: Vec<ButtonName>,
    from_input: bool,
}

impl TestSpeech {
    pub(super) fn hint(&self, dpad: Piece, confirm: Piece, back: Piece) -> Vec<Piece> {
        let word = |text: &str| Piece::Text(text.into());
        match self.guide {
            Some(GuideStep::Play) => vec![confirm, word("Play"), back, word("Skip")],
            Some(GuideStep::Speak) => vec![word("Hold to talk"), back, word("Skip")],
            Some(GuideStep::Done) => vec![confirm, word("Continue"), back, word("Exit")],
            None => {
                let mut hint = vec![dpad, word("Choose")];
                if self.sample().is_some() {
                    hint.extend([confirm, word("Play")]);
                } else if self.selected > TEST_SAMPLES.len() {
                    hint.extend([confirm, word("Start guide")]);
                }
                hint.extend([word("Hold to talk"), back, word("Back")]);
                hint
            }
        }
    }

    #[must_use]
    pub const fn session(&self) -> Option<u64> {
        match self.take {
            Some(take) => Some(take.session),
            None => None,
        }
    }

    #[must_use]
    pub fn sample(&self) -> Option<&'static str> {
        TEST_SAMPLES.get(self.selected).copied()
    }

    #[must_use]
    pub const fn playing(&self) -> bool {
        matches!(
            self.take,
            Some(Take {
                capture: Capture::Sample(_),
                ..
            })
        )
    }

    fn start(&mut self, session: u64, capture: Capture) -> SpeechEffect {
        self.result = None;
        self.interim.clear();
        self.take = Some(Take { session, capture });
        SpeechEffect::Start { session }
    }

    fn submit(&mut self) -> Option<SpeechEffect> {
        let take = self.take.as_mut()?;
        take.capture = Capture::Submitted;
        Some(SpeechEffect::Stop {
            session: take.session,
            transcribe: true,
        })
    }

    pub(super) fn cancel(&mut self) -> Option<SpeechEffect> {
        self.interim.clear();
        self.held.clear();
        let take = self.take.take()?;
        (take.capture != Capture::Submitted).then_some(SpeechEffect::Stop {
            session: take.session,
            transcribe: false,
        })
    }

    fn finish(&mut self, result: SpeechInput) {
        self.take = None;
        self.interim.clear();
        self.result = Some(result);
        self.guide = match self.guide {
            Some(GuideStep::Play) => Some(GuideStep::Speak),
            Some(GuideStep::Speak) => Some(GuideStep::Done),
            other => other,
        };
    }

    fn select(&mut self, name: ButtonName) {
        let last = TEST_SAMPLES.len().saturating_add(1);
        self.selected = if name == ButtonName::DpadRight {
            self.selected.saturating_add(1).min(last)
        } else if name == ButtonName::DpadLeft {
            self.selected.saturating_sub(1)
        } else {
            return;
        };
        self.result = None;
    }
}

impl Settings {
    pub(super) fn open_test_speech(&mut self, guide: bool) {
        self.release_buttons();
        self.test_speech = Some(TestSpeech {
            from_input: self.open && self.page == super::Page::Input,
            guide: guide.then_some(GuideStep::Play),
            ..TestSpeech::default()
        });
        self.open = true;
    }
}

impl Settings {
    pub(super) fn leave_test_speech(&mut self) {
        if let Some(mut page) = self.test_speech.take() {
            self.test_stop = page.cancel();
        }
    }
}

impl State {
    #[must_use]
    pub fn speech_guide_fits(&self) -> bool {
        !self.core.has_focused_window()
            && !self.settings.open
            && !self.test_blocked()
            && !self.mouse.active()
            && self.recording == super::Recording::Idle
            && self.take == super::Take::Idle
    }

    pub fn start_speech_guide(&mut self) {
        if self.speech_guide_fits() {
            self.settings.open_test_speech(true);
            self.end_live_take();
        }
    }

    pub(super) fn test_blocked(&self) -> bool {
        let invited = !self.choice_open()
            && self
                .launcher()
                .is_some_and(crate::launcher::Launcher::is_invitation);
        open_overlays(self).into_iter().any(|layer| {
            let harmless = matches!(layer, Overlay::Settings | Overlay::Mouse)
                || (invited && layer == Overlay::ChoiceList);
            !harmless
        })
    }

    pub(super) fn settle_test(&mut self, effects: &mut Vec<Effect>) {
        if self.settings.test_speech.is_some() && self.test_blocked() {
            self.settings.close(effects);
        }
        let stop = self.settings.test_stop.take();
        self.test_command(stop);
    }

    pub(super) fn end_live_take(&mut self) {
        self.launcher = None;
        self.take = super::Take::Idle;
        self.take_pad = None;
        self.record_presses
            .retain(|(_, owner)| !matches!(owner, super::RecordPress::Talk(_)));
        let (next, commands) = self
            .core
            .capture(core::mem::take(&mut self.speech), SpeechInput::Disconnected);
        self.speech = next;
        self.test_command(commands.into_iter().next());
    }

    pub fn set_sample_duration(&mut self, duration: Duration) {
        if let Some(take) = self
            .settings
            .test_speech
            .as_mut()
            .and_then(|page| page.take.as_mut())
            && let Capture::Sample(remaining) = &mut take.capture
        {
            *remaining = duration;
        }
    }

    fn test_command(&mut self, command: Option<SpeechEffect>) {
        if let Some(effect) = command
            && let Some(frame) = self.frames.last_mut()
        {
            frame.tasks.push_front(Task::SpeechEffect(effect));
        }
    }

    pub(super) fn advance_sample(&mut self, elapsed: Duration) {
        if let Some(page) = &mut self.settings.test_speech
            && let Some(take) = &mut page.take
            && let Capture::Sample(remaining) = &mut take.capture
        {
            *remaining = remaining.saturating_sub(elapsed);
            if remaining.is_zero() {
                let stop = page.submit();
                self.test_command(stop);
            }
        }
    }

    pub(super) fn test_input(&mut self, input: &SpeechInput) -> bool {
        let Some(page) = &mut self.settings.test_speech else {
            return input.is_test_reply();
        };
        let command = match input {
            SpeechInput::Available => {
                self.speech.set_available(true);
                None
            }
            SpeechInput::Unavailable => {
                self.speech.set_available(false);
                if page.take.is_some() {
                    page.finish(input.clone());
                }
                None
            }
            SpeechInput::Press
                if page.take.is_none() && matches!(page.guide, None | Some(GuideStep::Speak)) =>
            {
                self.speech
                    .test_session()
                    .map(|session| page.start(session, Capture::Voice))
            }
            SpeechInput::Release if page.take.is_some_and(|take| take.capture == Capture::Voice) => {
                page.submit()
            }
            SpeechInput::Cancel | SpeechInput::Disconnected | SpeechInput::Tap => page.cancel(),
            SpeechInput::Interim { session, text } if page.session() == Some(*session) => {
                text.as_str().clone_into(&mut page.interim);
                None
            }
            SpeechInput::Transcript { session, .. } | SpeechInput::Failed { session, .. }
                if page.session() == Some(*session) =>
            {
                page.finish(input.clone());
                None
            }
            SpeechInput::Press
            | SpeechInput::Release
            | SpeechInput::Interim { .. }
            | SpeechInput::Transcript { .. }
            | SpeechInput::Failed { .. } => None,
        };
        self.test_command(command);
        true
    }

    pub(super) fn test_event(&mut self, event: &Event, effects: &mut Vec<Effect>) -> bool {
        let Some(page) = &mut self.settings.test_speech else {
            return false;
        };
        match event {
            Event::Button { name, state } => {
                let began_here = page.pressed.contains(name);
                page.pressed.retain(|held| held != name);
                let passes = match state {
                    ButtonState::Released => !began_here,
                    ButtonState::Pressed => *name == ButtonName::Guide || self.core.guide_held(),
                };
                if passes {
                    return false;
                }
                if *state == ButtonState::Pressed {
                    page.pressed.push(*name);
                }
                self.test_button(*name, *state, effects);
            }
            Event::Speech { .. } => {}
            Event::Focus { .. } | Event::Tick { .. } => return false,
        }
        true
    }

    fn test_button(&mut self, name: ButtonName, button: ButtonState, effects: &mut Vec<Effect>) {
        let Some(page) = &mut self.settings.test_speech else {
            return;
        };
        let pressed = button == ButtonState::Pressed;
        if name == self.settings.pad_family.button(Role::Back) {
            if pressed {
                if page.from_input {
                    self.settings.leave_test_speech();
                } else {
                    self.settings.close(effects);
                }
            }
            return;
        }
        let chord = self.core.talk_buttons().0;
        if chord.contains(&name) {
            let complete = |held: &[ButtonName]| chord.iter().all(|member| held.contains(member));
            let before = complete(&page.held);
            page.held.retain(|held| *held != name);
            if pressed {
                page.held.push(name);
            }
            if before != complete(&page.held) {
                let input = if pressed {
                    SpeechInput::Press
                } else {
                    SpeechInput::Release
                };
                let _handled = self.test_input(&input);
            }
        } else if pressed && page.take.is_none() {
            if name == self.settings.pad_family.button(Role::Confirm) {
                self.confirm_test();
            } else if page.guide.is_none() {
                page.select(name);
            }
        }
    }

    fn confirm_test(&mut self) {
        let Some(page) = &mut self.settings.test_speech else {
            return;
        };
        match page.guide {
            Some(GuideStep::Done) => page.guide = None,
            Some(GuideStep::Speak) => {}
            None if page.selected > TEST_SAMPLES.len() => {
                page.selected = 0;
                page.guide = Some(GuideStep::Play);
            }
            None | Some(GuideStep::Play) => {
                if page.sample().is_some()
                    && let Some(session) = self.speech.test_session()
                {
                    let command = page.start(session, Capture::Sample(Duration::ZERO));
                    self.test_command(Some(command));
                }
            }
        }
    }
}
