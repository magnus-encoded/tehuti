//! Voice feedback driven by admitted capture events, routing outcomes and elapsed time.

use core::time::Duration;
use tehuti_protocol::{Action, Event};

use crate::speech::{SpeechEffect, SpeechFailure, SpeechInput};

pub const HEIGHT: i32 = 32;
pub const RESULT_LIFETIME: Duration = Duration::from_secs(3);
/// How long "Transcribing…" or "Resolving…" may wait for its turn before the bar drops it.
pub const WAIT_LIFETIME: Duration = Duration::from_secs(10);

/// The fixed-cell font used by the powerline and mapping ticker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Font {
    #[default]
    LiberationMono,
    Bitmap,
}

impl Font {
    /// Every font, in the order the settings tiles list them.
    pub const ALL: [Self; 2] = [Self::LiberationMono, Self::Bitmap];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::LiberationMono => "Liberation Mono",
            Self::Bitmap => "Bitmap",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Context,
    Unfocused,
    Live,
    Result,
    Error,
    Mode,
    ModeFocused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub text: String,
    pub tone: Tone,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bar {
    pub font: Font,
    context: Option<String>,
    focus: Option<(Option<String>, String)>,
    labels: Vec<(String, String)>,
    /// Labels of titled contexts, keyed by application id and exact window title.
    titled_labels: Vec<((String, String), String)>,
    agents: Vec<String>,
    windows: Vec<(String, bool)>,
    feedback: Option<Segment>,
    status: Option<String>,
    recording: bool,
    mode_chips: Vec<(String, bool)>,
    update_focus: Option<bool>,
    muted: bool,
    mic_muted: bool,
    adjuster: Option<Segment>,
    navigation: Option<Segment>,
    remaining: Option<Duration>,
    level: crate::Level,
    pub(crate) generation: u64,
    ticker: Ticker,
}

/// The mapping ticker's entries, whether it is hidden, and how long it has scrolled.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Ticker {
    entries: Option<std::sync::Arc<[crate::ticker::Entry]>>,
    hidden: bool,
    scrolled: Duration,
}

/// What the ticker shows now: its entries and the scroll step reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickerView {
    pub entries: std::sync::Arc<[crate::ticker::Entry]>,
    pub step: u64,
}

/// The chip text for a focused window.
///
/// A window titled by its agent launcher
/// (`agent`, or `agent: <project>`) shows the agent or the project; a window
/// whose context sets `label` shows the label; every other window shows its app id.
#[must_use]
pub fn context_label(
    app_id: Option<&str>,
    title: &str,
    label: Option<&str>,
    agents: &[String],
) -> Option<String> {
    for agent in agents
        .iter()
        .map(String::as_str)
        .filter(|agent| !agent.is_empty())
    {
        if title == agent {
            return Some(agent.into());
        }
        if let Some(project) = title
            .strip_prefix(agent)
            .and_then(|rest| rest.strip_prefix(": "))
            .map(str::trim)
            .filter(|project| !project.is_empty())
        {
            return Some(project.into());
        }
    }
    label.or(app_id).map(Into::into)
}

/// The short chip text for a window at columns level.
#[must_use]
pub fn window_label(
    label: Option<&str>,
    title: Option<&str>,
    app_id: Option<&str>,
    agents: &[String],
) -> String {
    context_label(app_id, title.unwrap_or_default(), label, agents).unwrap_or_else(|| "Untitled".into())
}

impl Bar {
    /// The short name of a window using the configured agent launchers.
    #[must_use]
    pub fn window_label(&self, label: Option<&str>, title: Option<&str>, app_id: Option<&str>) -> String {
        window_label(label, title, app_id, &self.agents)
    }

    #[must_use]
    pub const fn new() -> Self {
        Self {
            font: Font::LiberationMono,
            context: None,
            focus: None,
            labels: Vec::new(),
            titled_labels: Vec::new(),
            agents: Vec::new(),
            windows: Vec::new(),
            feedback: None,
            status: None,
            recording: false,
            mode_chips: Vec::new(),
            update_focus: None,
            muted: false,
            mic_muted: false,
            adjuster: None,
            navigation: None,
            remaining: None,
            level: crate::Level::App,
            generation: 0,
            ticker: Ticker {
                entries: None,
                hidden: false,
                scrolled: Duration::ZERO,
            },
        }
    }

    /// The ticker to draw, or `None` while it is disabled, hidden or empty.
    #[must_use]
    pub fn ticker(&self) -> Option<TickerView> {
        if self.ticker.hidden {
            return None;
        }
        let entries = self
            .ticker
            .entries
            .clone()
            .filter(|entries| !entries.is_empty())?;
        let step = self
            .ticker
            .scrolled
            .as_millis()
            .checked_div(crate::ticker::STEP.as_millis())
            .and_then(|step| u64::try_from(step).ok())
            .unwrap_or_default();
        Some(TickerView { entries, step })
    }

    /// Replaces the ticker entries, or disables it with `None`; new entries scroll from the start.
    pub(crate) fn set_ticker(&mut self, entries: Option<Vec<crate::ticker::Entry>>) {
        let entries = entries.map(std::sync::Arc::from);
        if entries != self.ticker.entries {
            self.ticker.entries = entries;
            self.ticker.scrolled = Duration::ZERO;
        }
    }

    pub(crate) const fn toggle_ticker(&mut self) {
        self.ticker.hidden = !self.ticker.hidden;
    }

    pub(crate) fn set_agents(&mut self, agents: Vec<String>) {
        self.agents = agents;
    }

    /// Sets the per-application chip labels and relabels the focused window.
    pub(crate) fn set_labels(
        &mut self,
        labels: Vec<(String, String)>,
        titled_labels: Vec<((String, String), String)>,
    ) {
        if labels != self.labels || titled_labels != self.titled_labels {
            self.labels = labels;
            self.titled_labels = titled_labels;
            if let Some((app_id, title)) = &self.focus {
                self.context = context_label(
                    app_id.as_deref(),
                    title,
                    self.label(app_id.as_deref(), title),
                    &self.agents,
                );
            }
        }
    }

    /// A titled context's own label for this exact window title, else the application's label.
    fn label(&self, app_id: Option<&str>, title: &str) -> Option<&str> {
        let app_id = app_id?;
        self.titled_labels
            .iter()
            .find(|((labelled, named), _)| labelled == app_id && named == title)
            .map(|(_, label)| label.as_str())
            .or_else(|| self.app_label(app_id))
    }

    fn app_label(&self, app_id: &str) -> Option<&str> {
        self.labels
            .iter()
            .find(|(labelled, _)| labelled == app_id)
            .map(|(_, label)| label.as_str())
    }

    #[must_use]
    pub const fn level(&self) -> crate::Level {
        self.level
    }

    #[must_use]
    pub fn segments(&self) -> Vec<Segment> {
        let mut segments: Vec<Segment> = if self.level == crate::Level::Columns && !self.windows.is_empty() {
            self.windows
                .iter()
                .map(|(title, focused)| Segment {
                    text: title.clone(),
                    tone: if *focused { Tone::Context } else { Tone::Unfocused },
                })
                .collect()
        } else {
            vec![Segment {
                text: self.context.clone().unwrap_or_else(|| "Desktop".into()),
                tone: Tone::Context,
            }]
        };
        if self.level == crate::Level::App
            && let Some((_, title)) = &self.focus
            && !title.is_empty()
            && self.context.as_deref() != Some(title.as_str())
        {
            segments.push(Segment {
                text: title.clone(),
                tone: Tone::Unfocused,
            });
        }
        if self.level == crate::Level::App
            && let Some(status) = &self.status
        {
            segments.push(Segment {
                text: status.clone(),
                tone: Tone::Result,
            });
        }
        if self.recording {
            segments.push(Segment {
                text: "REC".into(),
                tone: Tone::Error,
            });
        }
        segments.extend(self.mode_segments());
        self.append_status_segments(&mut segments);
        segments.extend(self.adjuster.clone());
        segments.extend(self.feedback.clone());
        segments.extend(self.navigation.clone());
        segments
    }

    fn append_status_segments(&self, segments: &mut Vec<Segment>) {
        if self.update_focus.is_some() {
            segments.push(Segment {
                text: crate::update::BAR_CHIP_LABEL.into(),
                tone: Tone::Live,
            });
        }
        if self.muted {
            segments.push(Segment {
                text: crate::sound::SoundCommand::mute_signpost(true).into(),
                tone: Tone::Error,
            });
        }
        if self.mic_muted {
            segments.push(Segment {
                text: crate::sound::SoundCommand::microphone_signpost(true).into(),
                tone: Tone::Error,
            });
        }
    }

    fn mode_segments(&self) -> impl Iterator<Item = Segment> + '_ {
        self.mode_chips.iter().map(|(label, focused)| Segment {
            text: label.clone(),
            tone: if *focused { Tone::ModeFocused } else { Tone::Mode },
        })
    }

    /// Active mode chips shown while their modes are active, with focus state.
    #[must_use]
    pub fn with_mode_chips(mut self, chips: Vec<(String, bool)>) -> Self {
        self.mode_chips = chips;
        self
    }

    pub(crate) fn set_mode_chips(&mut self, chips: Vec<(String, bool)>) {
        self.mode_chips = chips;
    }

    /// The segment the columns bar should scroll into view: a focused mode chip, else the focused window.
    #[must_use]
    pub fn focused_bar_segment(&self) -> Option<usize> {
        self.segments()
            .iter()
            .position(|segment| segment.tone == Tone::ModeFocused)
            .or_else(|| self.focused_window_segment())
    }

    /// Shows or hides the bar's `Update` chip and its D-pad focus highlight.
    pub const fn set_update(&mut self, available: bool, focused: bool) {
        self.update_focus = if available { Some(focused) } else { None };
    }

    /// Returns a copy with the `Update` chip visibility and focus highlight applied.
    #[must_use]
    pub const fn with_update(mut self, available: bool, focused: bool) -> Self {
        self.set_update(available, focused);
        self
    }

    /// True while the bar's `Update` chip is visible and focused by the D-pad.
    #[must_use]
    pub const fn update_focused(&self) -> bool {
        matches!(self.update_focus, Some(true))
    }

    /// The segment index of the `Update` chip, when it is visible.
    #[must_use]
    pub fn update_segment(&self) -> Option<usize> {
        let _focused = self.update_focus?;
        let mut index = if self.level == crate::Level::Columns && !self.windows.is_empty() {
            self.windows.len()
        } else {
            1
        };
        if self.level == crate::Level::App
            && let Some((_, title)) = &self.focus
            && !title.is_empty()
            && self.context.as_deref() != Some(title.as_str())
        {
            index = index.saturating_add(1);
        }
        if self.level == crate::Level::App && self.status.is_some() {
            index = index.saturating_add(1);
        }
        if self.recording {
            index = index.saturating_add(1);
        }
        Some(index.saturating_add(self.mode_chips.len()))
    }

    /// Keeps the recording indicator visible at every navigation level.
    #[must_use]
    pub const fn with_recording(mut self, recording: bool) -> Self {
        self.recording = recording;
        self
    }

    /// Whether speaker mute is shown on the bar.
    #[must_use]
    pub const fn muted(&self) -> bool {
        self.muted
    }

    /// Whether microphone mute is shown on the bar.
    #[must_use]
    pub const fn mic_muted(&self) -> bool {
        self.mic_muted
    }

    /// Keeps the speaker mute indicator visible at every navigation level.
    #[must_use]
    pub const fn with_muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// Keeps the microphone mute indicator visible at every navigation level.
    #[must_use]
    pub const fn with_mic_muted(mut self, muted: bool) -> Self {
        self.mic_muted = muted;
        self
    }

    pub(crate) fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        self.generation = self.generation.saturating_add(1);
        if muted {
            self.feedback = None;
            self.remaining = None;
        } else {
            self.result(crate::sound::SoundCommand::mute_signpost(false), Tone::Result);
        }
    }

    pub(crate) fn set_mic_muted(&mut self, muted: bool) {
        self.mic_muted = muted;
        self.generation = self.generation.saturating_add(1);
        if muted {
            self.feedback = None;
            self.remaining = None;
        } else {
            self.result(
                crate::sound::SoundCommand::microphone_signpost(false),
                Tone::Result,
            );
        }
    }

    pub(crate) fn sound_feedback(&mut self, text: &str, error: bool) {
        self.generation = self.generation.saturating_add(1);
        self.result(text, if error { Tone::Error } else { Tone::Result });
    }

    /// Shows a plugin's status text at app level.
    #[must_use]
    pub fn with_status(mut self, status: String) -> Self {
        self.status = Some(status);
        self
    }

    /// The segment belonging to the focused window, independent of feedback tones.
    #[must_use]
    pub fn focused_window_segment(&self) -> Option<usize> {
        self.windows.iter().position(|(_, focused)| *focused)
    }

    #[must_use]
    pub fn with_windows(mut self, windows: Vec<(String, bool)>) -> Self {
        self.windows = windows;
        self
    }

    /// Uses the shell's destination name for the current chip.
    #[must_use]
    pub fn with_destination(mut self, name: String) -> Self {
        self.context = Some(name);
        self
    }

    /// Shows an active adjuster's spoken unit name on the bar while adjusting.
    #[must_use]
    pub fn with_adjuster(mut self, text: String) -> Self {
        self.adjuster = Some(Segment {
            text,
            tone: Tone::Live,
        });
        self
    }

    /// Adds a workspace navigation chip independent of speech feedback.
    #[must_use]
    pub fn with_navigation(mut self, text: String) -> Self {
        self.navigation = Some(Segment {
            text,
            tone: Tone::Result,
        });
        self
    }

    /// Adds feedback to a bar view without changing its window focus.
    #[must_use]
    pub fn with_feedback(mut self, feedback: Segment) -> Self {
        self.feedback = Some(feedback);
        self
    }

    pub(crate) const fn set_level(&mut self, level: crate::Level) {
        self.level = level;
    }

    pub(crate) fn event(&mut self, event: &Event) {
        match event {
            Event::Focus { app_id, title } => {
                self.generation = self.generation.saturating_add(1);
                self.context = context_label(
                    app_id.as_deref(),
                    title,
                    self.label(app_id.as_deref(), title),
                    &self.agents,
                );
                self.focus = Some((app_id.clone(), title.clone()));
                self.feedback = None;
                self.remaining = None;
            }
            Event::Tick { elapsed } => {
                if self.ticker.entries.is_some() && !self.ticker.hidden {
                    self.ticker.scrolled = self.ticker.scrolled.saturating_add(*elapsed);
                }
                if let Some(remaining) = &mut self.remaining {
                    *remaining = remaining.saturating_sub(*elapsed);
                    if remaining.is_zero() {
                        self.feedback = None;
                        self.remaining = None;
                    }
                }
            }
            Event::Speech { text } => {
                self.generation = self.generation.saturating_add(1);
                if text.as_str().trim().is_empty() {
                    self.result("No speech", Tone::Error);
                } else {
                    self.wait("Resolving…");
                }
            }
            Event::Button { .. } => {}
        }
    }

    pub(crate) fn capture(&mut self, input: &SpeechInput, effects: &[SpeechEffect], fresh_press: bool) {
        match input {
            SpeechInput::Cancel | SpeechInput::Disconnected => {
                self.generation = self.generation.saturating_add(1);
                self.feedback = None;
                self.remaining = None;
            }
            SpeechInput::Unavailable => {
                self.generation = self.generation.saturating_add(1);
            }
            SpeechInput::Press if fresh_press && effects.is_empty() => {
                self.result("Speech unavailable", Tone::Error);
            }
            SpeechInput::Transcript { .. } | SpeechInput::Failed { .. } if effects.is_empty() => {
                self.clear_waiting();
            }
            SpeechInput::Press
            | SpeechInput::Release
            | SpeechInput::Available
            | SpeechInput::Interim { .. }
            | SpeechInput::Transcript { .. }
            | SpeechInput::Failed { .. } => {}
        }
        for effect in effects {
            match effect {
                SpeechEffect::Start { .. } => {
                    self.generation = self.generation.saturating_add(1);
                    self.live("Listening…");
                }
                SpeechEffect::Interim { text, .. } => self.live(text.as_str()),
                SpeechEffect::Stop { transcribe: true, .. } => self.wait("Transcribing…"),
                SpeechEffect::Stop {
                    transcribe: false, ..
                } => {
                    self.feedback = None;
                    self.remaining = None;
                }
                SpeechEffect::Speech { .. } => {}
                SpeechEffect::Failed { reason, .. } => self.result(
                    match reason {
                        SpeechFailure::Silent => "Mic silent",
                        SpeechFailure::Transcription => "Speech failed",
                    },
                    Tone::Error,
                ),
            }
        }
        if *input == SpeechInput::Unavailable {
            self.result("Speech unavailable", Tone::Error);
        }
    }

    /// A live segment that waits on the rest of its turn, so it also expires.
    fn wait(&mut self, text: &str) {
        self.live(text);
        self.remaining = Some(WAIT_LIFETIME);
    }

    /// Drops "Transcribing…" or "Resolving…" when the turn it waited on ended without a replacement.
    pub(crate) fn clear_waiting(&mut self) {
        if self
            .feedback
            .as_ref()
            .is_some_and(|segment| segment.tone == Tone::Live)
            && self.remaining.is_some()
        {
            self.feedback = None;
            self.remaining = None;
        }
    }

    pub(crate) fn clear_feedback(&mut self) {
        self.feedback = None;
        self.remaining = None;
    }

    fn live(&mut self, text: &str) {
        self.feedback = Some(Segment {
            text: text.into(),
            tone: Tone::Live,
        });
        self.remaining = None;
    }

    pub(crate) fn keyboard_feedback(&mut self, text: &str) {
        self.generation = self.generation.saturating_add(1);
        self.result(text, Tone::Result);
    }

    fn result(&mut self, text: &str, tone: Tone) {
        self.feedback = Some(Segment {
            text: text.into(),
            tone,
        });
        self.remaining = Some(RESULT_LIFETIME);
    }

    pub(crate) fn resolve(&mut self, actions: &[Action]) {
        for action in actions {
            let (text, tone) = match action {
                Action::Text { .. } => ("typed".into(), Tone::Result),
                Action::Key { key, .. } | Action::KeyDown { key } => (format!("{key:?}"), Tone::Result),
                Action::KeyUp { .. } => continue,
                Action::Launch { desktop_entry } => (desktop_entry.as_str().into(), Tone::Result),
                Action::Notice { text } => {
                    if text.as_str() == "NO SPEECH MAPPING" {
                        ("No speech mapping".into(), Tone::Error)
                    } else {
                        (text.as_str().into(), Tone::Result)
                    }
                }
                Action::SecretRequest { .. } => ("Confirm secret".into(), Tone::Result),
                Action::Close => ("Closed".into(), Tone::Result),
                Action::Layout { action } => (crate::ticker::layout_text(*action), Tone::Result),
                Action::ToggleTicker => ("Ticker".into(), Tone::Result),
                Action::UndoDictation => ("Undone".into(), Tone::Result),
                Action::CycleInfo => ("Info".into(), Tone::Result),
                Action::Quit => ("Quitting".into(), Tone::Result),
                Action::Restart => ("Restarting".into(), Tone::Result),
            };
            self.result(&text, tone);
        }
        self.clear_waiting();
    }
}

#[cfg(test)]
mod tests {
    use super::{Bar, Segment, Tone, WAIT_LIFETIME};
    use crate::speech::{SpeechEffect, SpeechInput};
    use core::time::Duration;
    use tehuti_protocol::{Action, Event, KeyName};

    fn waiting(bar: &mut Bar) {
        bar.capture(
            &SpeechInput::Release,
            &[SpeechEffect::Stop {
                session: 0,
                transcribe: true,
            }],
            false,
        );
        assert_eq!(
            bar.segments().last().map(|segment| segment.text.as_str()),
            Some("Transcribing…")
        );
    }

    #[test]
    fn a_dropped_transcript_clears_transcribing() {
        let mut bar = Bar::new();
        waiting(&mut bar);
        bar.capture(
            &SpeechInput::Transcript {
                session: 0,
                text: tehuti_protocol::Text::new("x".into()).unwrap(),
            },
            &[],
            false,
        );
        assert_eq!(bar.segments().len(), 1);
    }

    #[test]
    fn resolving_to_nothing_clears_the_live_segment() {
        let mut bar = Bar::new();
        bar.event(&Event::Speech {
            text: tehuti_protocol::Text::new("x".into()).unwrap(),
        });
        bar.resolve(&[Action::KeyUp { key: KeyName::Enter }]);
        assert_eq!(bar.segments().len(), 1);
    }

    #[test]
    fn a_waiting_segment_never_outlives_its_budget() {
        let mut bar = Bar::new();
        waiting(&mut bar);
        bar.event(&Event::Tick {
            elapsed: WAIT_LIFETIME + Duration::from_millis(1),
        });
        assert_eq!(bar.segments().len(), 1);
    }

    #[test]
    fn navigation_follows_speech_feedback() {
        let bar = Bar::new()
            .with_feedback(Segment {
                text: "Listening…".into(),
                tone: Tone::Live,
            })
            .with_navigation("UP · Writing".into());
        let texts: Vec<_> = bar.segments().into_iter().map(|segment| segment.text).collect();
        assert_eq!(texts, ["Desktop", "Listening…", "UP · Writing"]);
    }
}
