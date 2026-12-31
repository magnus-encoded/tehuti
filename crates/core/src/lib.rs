//! The pure core step: state and one event in, state and actions out.

use tehuti_protocol::{Action, ButtonName, ButtonState, Context, Event, GuideMode, KeyName, LayoutAction};

/// Shown once per focus on a window whose context gives Guide to the application.
const GUIDE_APP_NOTICE: &str = "GUIDE GOES TO THE APP. HOLD GUIDE+START 3 S TO QUIT TEHUTI";

/// The longest Guide press that still counts as a tap.
pub const GUIDE_TAP_WINDOW: core::time::Duration = core::time::Duration::from_millis(500);

/// What LB and RB drive; a Guide tap switches between the two.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Level {
    /// LB and RB route to the focused app's context like any other button.
    #[default]
    App,
    /// LB and RB move focus one column left or right.
    Columns,
}

impl Level {
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::App => Self::Columns,
            Self::Columns => Self::App,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::App => "app level",
            Self::Columns => "columns level",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum WindowFocus {
    #[default]
    Absent,
    Present,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    contexts: Vec<Context>,
    focused_app_id: Option<String>,
    focused_title: String,
    window_focus: WindowFocus,
    context_ancestors: Option<(Option<String>, Vec<String>)>,
    pad_taken_back: bool,
    guide_held: Option<core::time::Duration>,
    guide_tap: Option<core::time::Duration>,
    guide_preview: Option<guide_preview::Preview>,
    start_held: bool,
    start_in_chord: bool,
    level: Level,
    menu: Option<menu::Menu>,
    menu_entries: Vec<String>,
    menu_hidden: Vec<menu::Command>,
    menu_buttons: Vec<ButtonName>,
    /// D-pad buttons pressed with Guide held, so a repeat does nothing and their release is consumed even after Guide.
    chord_buttons: Vec<ButtonName>,
    pending: Vec<plugin::Pending>,
    ended: Vec<plugin::Ended>,
    confirmation: Option<Confirmation>,
    bar: bar::Bar,
    held_keys: Vec<(ButtonName, KeyName)>,
    pad_family: pad::PadFamily,
    controller_talk: Option<ButtonName>,
    pressed_talk: Option<ButtonName>,
    controller_buttons: Option<Vec<ButtonName>>,
    talk_notices: std::collections::BTreeSet<(String, String)>,
    record: RecordState,
    app_names: Vec<(String, String)>,
    app_queries: std::collections::BTreeSet<String>,
    /// Invoke words each plugin supplies, kept per plugin so its exit clears exactly its own.
    plugin_invoke_words: Vec<(usize, Vec<String>)>,
    sticks: stick_actions::StickActions,
    /// Characters of the last dictated phrase, while nothing else was typed after it.
    dictated: Option<(usize, Option<bool>)>,
    /// The button whose undo press is still held, so it repeats Backspace.
    undo_hold: Option<UndoHold>,
    dictation_field: dictation::DictationField,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct RecordState {
    held: bool,
    suspended: bool,
}

/// A held undo button: how long it has been down and when its next Backspace is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UndoHold {
    button: ButtonName,
    level: Level,
    held: core::time::Duration,
    next: core::time::Duration,
}

/// Most Backspaces one tick may owe, so a stalled clock cannot flood the focused window.
const MAX_REPEATS_PER_TICK: usize = 64;

impl State {
    /// Expands undo into backspaces and remembers what a spoken phrase typed, until anything else is typed.
    pub(crate) fn track_dictation(&mut self, event: &Event, actions: Vec<Action>) -> Vec<Action> {
        if matches!(event, Event::Focus { .. }) {
            self.dictated = None;
        }
        self.track_actions(matches!(event, Event::Speech { .. }), actions)
    }

    fn track_actions(&mut self, spoken: bool, actions: Vec<Action>) -> Vec<Action> {
        let mut tracked = Vec::with_capacity(actions.len());
        for action in actions {
            match action {
                Action::UndoDictation => {
                    let (count, after_word) = self.dictated.take().unwrap_or((1, None));
                    self.dictation_field.after_word = after_word;
                    tracked.extend((0..count).map(|_| Action::Key {
                        key: KeyName::Backspace,
                        mods: Vec::new(),
                    }));
                }
                Action::Text { ref text } => {
                    let before = self.dictation_field.after_word;
                    self.dictated = spoken.then(|| (text.as_str().chars().count(), before));
                    if self.dictation_field.after_word.is_some() {
                        self.dictation_field.after_word = text
                            .as_str()
                            .chars()
                            .next_back()
                            .map(|last| !last.is_whitespace());
                    }
                    tracked.push(action);
                }
                Action::Key { .. }
                | Action::KeyDown { .. }
                | Action::Sequence { .. }
                | Action::SecretRequest { .. } => {
                    self.dictated = None;
                    self.dictation_field.after_word = None;
                    tracked.push(action);
                }
                Action::Launch { .. }
                | Action::Close
                | Action::Quit
                | Action::Restart
                | Action::Notice { .. }
                | Action::Layout { .. }
                | Action::KeyUp { .. }
                | Action::ToggleTicker
                | Action::CycleInfo => tracked.push(action),
            }
        }
        tracked
    }

    /// Starts, ends and advances the Backspace repeat of a held undo button.
    fn repeat_undo(&mut self, event: &Event, undone: bool) -> Vec<Action> {
        if self.menu.is_some() || self.undo_hold.is_some_and(|hold| hold.level != self.level) {
            self.undo_hold = None;
        }
        match event {
            Event::Button {
                name,
                state: ButtonState::Pressed,
            } if undone => {
                self.undo_hold = Some(UndoHold {
                    button: *name,
                    level: self.level,
                    held: core::time::Duration::ZERO,
                    next: self.keyboard_repeat().delay(),
                });
            }
            Event::Button {
                name,
                state: ButtonState::Released,
            } => {
                if self.undo_hold.is_some_and(|hold| hold.button == *name) {
                    self.undo_hold = None;
                }
            }
            Event::Focus { .. } => self.undo_hold = None,
            Event::Tick { elapsed } => {
                let repeat = self.keyboard_repeat();
                let delay = repeat.delay();
                let Some(hold) = &mut self.undo_hold else {
                    return Vec::new();
                };
                hold.held = hold.held.saturating_add(*elapsed);
                let mut due = 0;
                while hold.held >= hold.next && due < MAX_REPEATS_PER_TICK {
                    due = due.saturating_add(1);
                    hold.next = hold
                        .next
                        .saturating_add(repeat.interval(hold.next.saturating_sub(delay)));
                }
                if hold.held >= hold.next {
                    // A stalled clock owes more than the cap: drop the backlog.
                    hold.next = hold
                        .held
                        .saturating_add(repeat.interval(hold.held.saturating_sub(delay)));
                }
                return (0..due)
                    .map(|_| Action::Key {
                        key: KeyName::Backspace,
                        mods: Vec::new(),
                    })
                    .collect();
            }
            Event::Button { .. } | Event::Speech { .. } => {}
        }
        Vec::new()
    }

    pub fn set_menu_entries(&mut self, entries: Vec<String>) {
        self.menu_entries = entries;
    }

    /// Built-in menu commands with nothing to run; the menu leaves them out.
    pub fn set_menu_hidden(&mut self, hidden: Vec<menu::Command>) {
        self.menu_hidden = hidden;
    }

    #[must_use]
    pub fn new_menu(&self) -> menu::Menu {
        menu::Menu::new(self.pad_family)
            .with_entries(self.menu_entries.clone())
            .with_hidden(self.menu_hidden.clone())
    }

    fn configured_talk(&self) -> (&[ButtonName], ownership::TalkSource) {
        use ownership::TalkSource;
        if let Some(own) = focused_context(self).and_then(Context::own_push_to_talk) {
            return (own, TalkSource::Context);
        }
        global_context(self).map_or((&[ButtonName::Record][..], TalkSource::Default), |context| {
            (context.push_to_talk_buttons(), TalkSource::Global)
        })
    }

    fn supports_talk(&self, chord: &[ButtonName]) -> bool {
        self.controller_buttons
            .as_ref()
            .is_none_or(|buttons| chord.iter().all(|member| buttons.contains(member)))
    }

    #[must_use]
    pub fn talk_buttons(&self) -> (&[ButtonName], ownership::TalkSource) {
        use ownership::TalkSource;
        if let Some(button) = &self.pressed_talk {
            return (core::slice::from_ref(button), TalkSource::Controller);
        }
        let (chord, source) = self.configured_talk();
        let available = self.supports_talk(chord);
        if chord.is_empty() || (source == TalkSource::Context && available && self.record_override_active()) {
            return (chord, source);
        }
        if let Some(button) = &self.controller_talk
            && self.supports_talk(core::slice::from_ref(button))
        {
            return (core::slice::from_ref(button), TalkSource::Controller);
        }
        if available {
            return (chord, source);
        }
        let buttons = self.controller_buttons.as_deref().unwrap_or_default();
        for preferred in [
            ButtonName::Record,
            ButtonName::Start,
            ButtonName::Select,
            ButtonName::South,
        ] {
            if let Some(button) = buttons.iter().find(|button| **button == preferred) {
                return (core::slice::from_ref(button), TalkSource::Default);
            }
        }
        (
            buttons.first().map_or(&[][..], core::slice::from_ref),
            TalkSource::Default,
        )
    }

    fn talk_notice(&mut self) -> Option<Action> {
        let (chord, source) = self.configured_talk();
        if !self.has_focused_window() || self.supports_talk(chord) {
            return None;
        }
        let app = if source == ownership::TalkSource::Context {
            focused_context(self)?.app_id()
        } else {
            GLOBAL_APP_ID
        };
        let button = *self.talk_buttons().0.first()?;
        let label = dispatch::button_label(self.pad_family, button);
        if !self.talk_notices.insert((app.to_owned(), label.clone())) {
            return None;
        }
        let text = tehuti_protocol::Text::new(format!("Hold {label} to talk on this pad")).ok()?;
        Some(Action::Notice { text })
    }

    fn record_override_active(&self) -> bool {
        self.pressed_talk.is_none()
            && self.level == Level::App
            && !self.record.suspended
            && !self.passthrough_context()
            && self.menu.is_none()
            && focused_context(self).is_some_and(|context| {
                context.record_action().is_some()
                    && context
                        .own_push_to_talk()
                        .is_some_and(|chord| self.supports_talk(chord))
            })
    }

    fn record_action_input(&mut self, event: &Event) -> Option<Vec<Action>> {
        let Event::Button {
            name: ButtonName::Record,
            state: button,
        } = event
        else {
            return None;
        };
        if self.record.held {
            if *button == ButtonState::Released {
                self.record.held = false;
            }
            return Some(Vec::new());
        }
        if *button == ButtonState::Pressed && self.record_override_active() {
            self.record.held = true;
            return Some(
                focused_context(self)
                    .and_then(Context::record_action)
                    .into_iter()
                    .collect(),
            );
        }
        None
    }

    #[must_use]
    pub fn passthrough(&self) -> bool {
        self.passthrough_context() && !self.pad_taken_back && self.level == Level::App
    }

    /// Whether passthrough is active through a virtual controller with plugin overrides.
    #[must_use]
    pub fn virtual_pad(&self) -> bool {
        self.passthrough() && focused_context(self).is_some_and(Context::virtual_pad)
    }

    /// Who receives Guide now: the focused context's choice at the app level, else Tehuti alone.
    #[must_use]
    pub fn guide_mode(&self) -> GuideMode {
        if self.passthrough() {
            focused_context(self).map_or(GuideMode::Tehuti, Context::guide_mode)
        } else {
            GuideMode::Tehuti
        }
    }

    /// Whether a Guide press reaches the application through the virtual pad.
    #[must_use]
    pub fn guide_forwarded(&self) -> bool {
        self.guide_mode() != GuideMode::Tehuti
    }

    /// Whether `app_id` and `title` name the focused window.
    pub(crate) fn has_focus(&self, app_id: Option<&str>, title: &str) -> bool {
        self.focused_app_id.as_deref() == app_id && self.focused_title == title
    }

    pub(crate) fn passthrough_context(&self) -> bool {
        focused_context(self).is_some_and(Context::passthrough)
    }

    #[must_use]
    pub const fn bar(&self) -> &bar::Bar {
        &self.bar
    }

    pub(crate) const fn set_bar_update_marker(&mut self, marked: bool) {
        self.bar.set_update_marker(marked);
    }

    pub(crate) const fn bar_mut(&mut self) -> &mut bar::Bar {
        &mut self.bar
    }

    pub(crate) fn in_chord(&self, name: ButtonName) -> bool {
        self.chord_buttons.contains(&name)
    }

    /// The Guide chord set while the Guide preview is up, with live mute state.
    #[must_use]
    pub fn guide_preview(&self) -> Option<guide_preview::ChordSet> {
        self.guide_preview
            .filter(|preview| preview.visible())
            .map(|_| guide_preview::ChordSet::guide(self.bar.muted(), self.bar.mic_muted()))
    }

    /// A press of any button but Guide or a face button hides the Guide preview.
    pub(crate) fn hide_guide_preview_on(&mut self, event: &Event) {
        if let Event::Button {
            name,
            state: ButtonState::Pressed,
        } = event
            && *name != ButtonName::Guide
            && !guide_preview::is_face_button(*name)
        {
            self.guide_preview = None;
        }
    }

    pub fn capture(
        &mut self,
        state: speech::SpeechState,
        input: speech::SpeechInput,
    ) -> (speech::SpeechState, Vec<speech::SpeechEffect>) {
        let fresh_press = !state.held;
        let observation = input.clone();
        let (next, effects) = speech::speech_step(state, input);
        self.bar.capture(&observation, &effects, fresh_press);
        (next, effects)
    }

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_contexts(contexts: Vec<Context>) -> Self {
        let mut state = Self {
            contexts,
            focused_app_id: None,
            focused_title: String::new(),
            window_focus: WindowFocus::Absent,
            context_ancestors: None,
            pad_taken_back: false,
            guide_held: None,
            guide_tap: None,
            guide_preview: None,
            start_held: false,
            start_in_chord: false,
            level: Level::App,
            menu: None,
            menu_entries: Vec::new(),
            menu_hidden: Vec::new(),
            menu_buttons: Vec::new(),
            chord_buttons: Vec::new(),
            pending: Vec::new(),
            ended: Vec::new(),
            confirmation: None,
            bar: bar::Bar::new(),
            held_keys: Vec::new(),
            pad_family: pad::PadFamily::Letters,
            controller_talk: None,
            pressed_talk: None,
            controller_buttons: None,
            talk_notices: std::collections::BTreeSet::new(),
            record: RecordState::default(),
            app_names: Vec::new(),
            app_queries: std::collections::BTreeSet::new(),
            plugin_invoke_words: Vec::new(),
            sticks: stick_actions::StickActions::default(),
            dictated: None,
            undo_hold: None,
            dictation_field: dictation::DictationField::default(),
        };
        state.refresh_ticker();
        state.refresh_labels();
        state
    }

    pub const fn set_dictation_field(&mut self, active: bool, kind: keyboard::FieldKind) {
        self.dictation_field.kind = if active { kind } else { keyboard::FieldKind::Normal };
        if !active {
            self.dictation_field.lines = dictation::FieldLines::Unknown;
            self.dictation_field.after_word = None;
        }
    }

    pub const fn set_dictation_lines(&mut self, lines: dictation::FieldLines) {
        self.dictation_field.lines = lines;
    }

    pub fn set_dictation_surrounding(&mut self, surrounding: Option<(&str, usize, usize)>) {
        self.dictation_field.after_word =
            surrounding.and_then(|(text, cursor, anchor)| dictation::after_word(text, cursor, anchor));
    }

    pub const fn forget_dictation(&mut self) {
        self.dictated = None;
    }

    /// Supplies nearest-first launcher application ids for one focused window.
    pub fn set_context_ancestors(&mut self, app_id: Option<String>, ancestors: Vec<String>) {
        self.context_ancestors = Some((app_id, ancestors));
        self.refresh_ticker();
    }

    #[must_use]
    pub fn focused_zoom(&self) -> Option<&tehuti_protocol::ZoomConfig> {
        focused_context(self)
            .map(Context::zoom)
            .filter(|zoom| !zoom.is_empty())
    }

    pub const fn set_window_focused(&mut self, focused: bool) {
        self.window_focus = if focused {
            WindowFocus::Present
        } else {
            WindowFocus::Absent
        };
    }

    #[must_use]
    pub const fn has_focused_window(&self) -> bool {
        matches!(self.window_focus, WindowFocus::Present)
            || self.focused_app_id.is_some()
            || !self.focused_title.is_empty()
    }

    fn own_focused_context(&self) -> Option<&Context> {
        self.focused_app_id
            .as_deref()
            .and_then(|app_id| own_context(&self.contexts, app_id, &self.focused_title))
    }

    #[must_use]
    pub fn is_terminal(&self) -> bool {
        self.dictation_field.kind == keyboard::FieldKind::Terminal || self.terminal_config().0
    }

    fn marked_terminal(&self) -> bool {
        self.own_focused_context()
            .and_then(|context| context.keyboard().terminal)
            .unwrap_or(false)
    }

    #[must_use]
    pub fn clipboard_actions(&self, verb: clipboard::ClipboardVerb) -> Vec<Action> {
        verb.actions(
            self.own_focused_context().map(Context::clipboard),
            self.has_focused_window(),
            self.is_terminal(),
        )
    }

    /// Resolves the focused app's dimming policy over the global context.
    #[must_use]
    pub fn dim_config(&self) -> (bool, f32, core::time::Duration) {
        let global = self
            .contexts
            .iter()
            .find(|context| context.app_id() == "*")
            .map(Context::dim);
        let active = focused_context(self).map(Context::dim);
        let enabled = active
            .and_then(|config| config.enabled)
            .or_else(|| global.and_then(|config| config.enabled))
            .unwrap_or(true);
        let strength = active
            .and_then(|config| config.strength)
            .or_else(|| global.and_then(|config| config.strength))
            .map_or(0.67, tehuti_protocol::DimStrength::multiplier);
        let fade = active
            .and_then(|config| config.fade_ms)
            .or_else(|| global.and_then(|config| config.fade_ms))
            .unwrap_or(100);
        (
            enabled,
            strength,
            core::time::Duration::from_millis(u64::from(fade)),
        )
    }

    /// Resolves per-application keyboard options over the `*` global context.
    #[must_use]
    pub fn keyboard_config(&self) -> (tehuti_protocol::OnTextField, tehuti_protocol::ButtonName) {
        let global = self.contexts.iter().find(|context| context.app_id() == "*");
        let active = focused_context(self);
        let mode = active
            .and_then(|context| context.keyboard().on_text_field)
            .or_else(|| global.and_then(|context| context.keyboard().on_text_field))
            .unwrap_or(tehuti_protocol::OnTextField::Button);
        let button = active
            .and_then(|context| context.keyboard().button)
            .or_else(|| global.and_then(|context| context.keyboard().button))
            .unwrap_or_else(|| self.pad_family.button(pad::Role::Keyboard));
        (mode, button)
    }

    /// Resolves draft retention over the global context, defaulting to discard.
    #[must_use]
    pub fn keep_keyboard_draft(&self) -> bool {
        let global = self.contexts.iter().find(|context| context.app_id() == "*");
        focused_context(self)
            .and_then(|context| context.keyboard().keep_draft)
            .or_else(|| global.and_then(|context| context.keyboard().keep_draft))
            .unwrap_or(false)
    }

    /// Resolves the D-pad hold-repeat speeds over the global context.
    #[must_use]
    pub fn keyboard_repeat(&self) -> keyboard::Repeat {
        let global = self.contexts.iter().find(|context| context.app_id() == "*");
        let active = focused_context(self);
        let pick = |field: fn(&tehuti_protocol::KeyboardConfig) -> Option<u16>| {
            active
                .and_then(|context| field(context.keyboard()))
                .or_else(|| global.and_then(|context| field(context.keyboard())))
        };
        keyboard::Repeat::new(
            pick(|config| config.repeat_delay_ms),
            pick(|config| config.repeat_rate),
            pick(|config| config.repeat_max_rate),
            pick(|config| config.repeat_ramp_ms),
        )
    }

    /// Resolves the left-stick word-picking speeds over the global context.
    #[must_use]
    pub fn keyboard_word_repeat(&self) -> keyboard::WordRepeat {
        let global = self.contexts.iter().find(|context| context.app_id() == "*");
        let active = focused_context(self);
        let pick = |field: fn(&tehuti_protocol::KeyboardConfig) -> Option<u16>| {
            active
                .and_then(|context| field(context.keyboard()))
                .or_else(|| global.and_then(|context| field(context.keyboard())))
        };
        keyboard::WordRepeat::new(
            pick(|config| config.word_repeat_from),
            pick(|config| config.word_repeat_delay_ms),
            pick(|config| config.word_min_rate),
            pick(|config| config.word_max_rate),
        )
    }

    /// Whether the focused context marks a terminal, plus its legacy level-opening option.
    #[must_use]
    pub fn terminal_config(&self) -> (bool, bool) {
        let global = self.contexts.iter().find(|context| context.app_id() == "*");
        let active = focused_context(self);
        let opens = active
            .and_then(|context| context.keyboard().open_on_app_level)
            .or_else(|| global.and_then(|context| context.keyboard().open_on_app_level))
            .unwrap_or(true);
        (self.marked_terminal(), opens)
    }

    /// The role positions and glyphs of the connected pad.
    #[must_use]
    pub const fn pad_family(&self) -> pad::PadFamily {
        self.pad_family
    }

    /// Configures the launcher names recognized in focused window titles.
    #[must_use]
    pub fn with_bar_agents(mut self, agents: Vec<String>) -> Self {
        self.bar.set_agents(agents);
        self
    }

    /// Swaps the contexts and keeps focus, held buttons and pending plugin decisions.
    pub fn replace_contexts(&mut self, contexts: Vec<Context>) {
        self.contexts = contexts;
        self.talk_notices.clear();
        self.undo_hold = None;
        self.refresh_ticker();
        self.refresh_labels();
    }

    /// The extra invoke words application plugins currently supply.
    #[must_use]
    pub fn plugin_invoke_words(&self) -> Vec<String> {
        self.plugin_invoke_words
            .iter()
            .flat_map(|(_, words)| words.iter().cloned())
            .collect()
    }

    /// Replaces one plugin's extra invoke words for the focused window.
    pub fn set_plugin_invoke_words(&mut self, plugin: usize, words: Vec<String>) {
        if let Some((_, current)) = self
            .plugin_invoke_words
            .iter_mut()
            .find(|(owner, _)| *owner == plugin)
        {
            *current = words;
        } else if !words.is_empty() {
            self.plugin_invoke_words.push((plugin, words));
            self.plugin_invoke_words.sort_by_key(|(owner, _)| *owner);
        }
    }

    /// Supplies each application's desktop entry `Name`, keyed by app id.
    pub fn set_app_names(&mut self, names: Vec<(String, String)>) {
        self.app_queries = names
            .iter()
            .map(|(_, name)| tehuti_protocol::normalize_phrase(name))
            .filter(|query| !query.is_empty())
            .collect();
        self.app_names = names;
        self.refresh_labels();
    }

    /// The bar chip label for windows of `app_id`: the context's label, else the desktop entry name.
    #[must_use]
    pub fn label(&self, app_id: Option<&str>) -> Option<&str> {
        let app_id = app_id?;
        untitled_context(&self.contexts, app_id)
            .and_then(Context::label)
            .or_else(|| {
                let key = AppIdentity::new(app_id).key()?;
                self.app_names
                    .iter()
                    .find(|(named, _)| named == key)
                    .map(|(_, name)| name.as_str())
            })
    }

    /// Hands the bar every known label, so the focus chip can use it.
    fn refresh_labels(&mut self) {
        let labels = self
            .contexts
            .iter()
            .map(Context::app_id)
            .filter_map(|app_id| {
                let key = AppIdentity::new(app_id).key()?;
                Some((key.to_owned(), self.label(Some(app_id))?.to_owned()))
            })
            .chain(self.app_names.iter().cloned())
            .collect();
        let titled = self
            .contexts
            .iter()
            .filter(|context| context.app_id() != GLOBAL_APP_ID && !context.title_match().is_none())
            .map(|context| {
                (
                    (context.app_id().to_owned(), context.title_match().clone()),
                    context.label().map(str::to_owned),
                )
            })
            .collect();
        self.bar.set_labels(labels, titled);
    }

    /// Names buttons on the ticker as the pad in use prints them.
    pub fn set_pad_family(&mut self, family: pad::PadFamily) {
        if family != self.pad_family {
            self.pad_family = family;
            if let Some(menu) = &mut self.menu {
                menu.set_pad_family(family);
            }
            self.refresh_ticker();
        }
    }

    /// The mapped phrase a transcript reaches only by fuzzy matching, for the log.
    #[must_use]
    pub fn fuzzy_speech_match(&self, phrase: &str) -> Option<tehuti_protocol::FuzzyMatch> {
        fuzzy_speech_match(focused_context(self), global_context(self), phrase)
    }

    /// Whether the focused or global context maps the phrase, exactly, folded, by plural or fuzzily.
    #[must_use]
    pub fn context_maps_speech(&self, phrase: &str) -> bool {
        let (focused, global) = (focused_context(self), global_context(self));
        [focused, global]
            .into_iter()
            .flatten()
            .any(|context| maps_phrase(context, phrase))
            || fuzzy_speech_match(focused, global, phrase).is_some()
    }

    /// Hides a shown mapping ticker or shows a hidden one; the choice outlasts focus changes.
    pub const fn toggle_ticker(&mut self) {
        self.bar.toggle_ticker();
    }

    fn set_pad_taken_back(&mut self, taken_back: bool) {
        if self.pad_taken_back != taken_back {
            self.pad_taken_back = taken_back;
            self.refresh_ticker();
        }
    }

    /// Rebuilds the ticker from the focused context, or disables it there.
    fn refresh_ticker(&mut self) {
        let focused = focused_context(self);
        let global = global_context(self);
        let entries = ticker::enabled_for(focused, global).then(|| {
            ticker::entries_for(
                focused,
                global,
                self.pad_family,
                self.level,
                self.sticks.active_modifier(),
                self.passthrough(),
            )
        });
        self.bar.set_ticker(entries);
    }

    #[must_use]
    pub fn command_overlay_groups(&self) -> Vec<command_overlay::Group> {
        let focused = focused_context(self);
        let global = global_context(self);
        command_overlay::build_groups(
            focused,
            global,
            self.focused_app_id.as_deref(),
            self.pad_family,
            self.level,
            self.sticks.active_modifier(),
            self.passthrough(),
        )
    }

    /// Whether the focused context's `[sticks]` maps `stick`, which then leaves mouse mode.
    #[must_use]
    pub fn maps_stick(&self, stick: tehuti_protocol::Stick) -> bool {
        focused_context(self).is_some_and(|context| context.maps_stick(stick))
    }

    /// The actions the focused context's `[sticks]` fire for one tick of stick samples.
    pub fn stick_actions(
        &mut self,
        elapsed: core::time::Duration,
        left: (i16, i16),
        right: (i16, i16),
    ) -> Vec<Action> {
        let mut sticks = core::mem::take(&mut self.sticks);
        let mut actions = Vec::new();
        if let Some(context) = focused_context(self) {
            for mapping in sticks.tick_mappings(context, elapsed, left, right) {
                if mapping.confirm {
                    self.confirmation = Some(Confirmation {
                        label: ticker::action_text(&mapping.action),
                        action: mapping.action.clone(),
                        spoken: false,
                    });
                    break;
                }
                actions.push(mapping.action.clone());
            }
        }
        self.sticks = sticks;
        actions
    }

    /// The face button whose `[sticks]` layer applies, if one is held.
    #[must_use]
    pub fn held_stick_modifier(&self) -> Option<ButtonName> {
        self.sticks.active_modifier()
    }

    /// The installed contexts, in priority order.
    #[must_use]
    pub fn contexts(&self) -> &[Context] {
        &self.contexts
    }

    /// Cancels controller holds when the device disconnects or the seat pauses.
    pub fn controller_disconnected(&mut self) {
        self.undo_hold = None;
        self.guide_held = None;
        self.guide_tap = None;
        self.guide_preview = None;
        self.start_held = false;
        self.start_in_chord = false;
        self.menu = None;
        self.menu_buttons.clear();
        self.chord_buttons.clear();
    }

    /// Releases every key a held button keeps down, each key once.
    pub fn release_held_keys(&mut self) -> Vec<Action> {
        let mut released: Vec<KeyName> = Vec::new();
        for (_, key) in self.held_keys.drain(..) {
            if !released.contains(&key) {
                released.push(key);
            }
        }
        released.into_iter().map(|key| Action::KeyUp { key }).collect()
    }

    /// Ends `button`'s hold; its key goes up once no other held button keeps it down.
    pub fn release_held_button(&mut self, button: ButtonName) -> Option<Action> {
        let index = self.held_keys.iter().position(|(held, _)| *held == button)?;
        let (_, key) = self.held_keys.remove(index);
        (!self.held_keys.iter().any(|(_, other)| *other == key)).then_some(Action::KeyUp { key })
    }

    /// The system menu, for drawing it independently of plugins.
    #[must_use]
    pub const fn menu(&self) -> Option<&menu::Menu> {
        self.menu.as_ref()
    }

    pub const fn set_controller_push_to_talk(&mut self, button: Option<ButtonName>) {
        self.controller_talk = button;
    }

    #[must_use]
    pub fn push_to_talk(&self, button: ButtonName) -> bool {
        self.talk_buttons().0.contains(&button)
    }

    /// Whether Guide is down, so Start belongs to the escape chord.
    #[must_use]
    pub const fn guide_held(&self) -> bool {
        self.guide_held.is_some()
    }

    /// Shows on the bar what the on-screen keyboard did with speech.
    pub(crate) fn keyboard_feedback(&mut self, text: &str) {
        self.bar.keyboard_feedback(text);
    }

    /// Shows a completed spoken adjustment unit on the bar.
    pub(crate) fn bar_result(&mut self, text: &str) {
        self.bar.keyboard_feedback(text);
    }

    pub(crate) fn clear_bar_feedback(&mut self) {
        self.bar.clear_feedback();
    }

    /// Drops a waiting "Transcribing…" or "Resolving…" segment when a core adjuster takes the phrase.
    pub(crate) fn clear_bar_waiting(&mut self) {
        self.bar.clear_waiting();
    }

    /// What the shoulder buttons currently drive.
    #[must_use]
    pub const fn level(&self) -> Level {
        self.level
    }

    pub(crate) fn take_ended(&mut self) -> Vec<plugin::Ended> {
        core::mem::take(&mut self.ended)
    }

    pub(crate) fn hold_transcript(
        &mut self,
        key: &plugin::RequestKey,
        transcript: &mut dispatch::transcript::Held,
    ) {
        if let Some(pending) = self.pending.iter_mut().find(|pending| pending.holds(key)) {
            pending.transcript = core::mem::take(transcript);
        }
    }

    pub(crate) fn take_pending_transcripts(&mut self) -> Vec<dispatch::transcript::Transcript> {
        self.pending
            .iter_mut()
            .filter_map(|pending| pending.transcript.take())
            .collect()
    }

    /// Plugin decisions still awaiting a reply, expiry or plugin exit.
    #[must_use]
    pub const fn pending_decisions(&self) -> usize {
        self.pending.len()
    }
}

/// Advances the core by one event. Performs no I/O.
#[must_use]
pub fn step(state: State, event: &Event) -> (State, Vec<Action>) {
    let (next, actions, _) = step_with_plugin(state, event, false);
    (next, actions)
}

/// Routes to a plugin in place of the active context after higher layers consume input.
#[must_use]
pub fn step_with_plugin(mut state: State, event: &Event, plugin_active: bool) -> (State, Vec<Action>, bool) {
    if !matches!(event, Event::Focus { .. }) {
        state.bar.event(event);
    }
    let released = match event {
        Event::Button {
            name,
            state: ButtonState::Released,
        } => state.release_held_button(*name),
        Event::Button { .. } | Event::Focus { .. } | Event::Tick { .. } | Event::Speech { .. } => None,
    };
    let level = state.level;
    let mut fallen = match event {
        Event::Tick { elapsed } => plugin::expire(&mut state, *elapsed),
        Event::Focus { .. } => plugin::expire(&mut state, core::time::Duration::MAX),
        Event::Button { .. } | Event::Speech { .. } => Vec::new(),
    };
    let (mut next, mut actions, routed) = route(state, event, plugin_active);
    if matches!(event, Event::Focus { .. }) {
        next.sticks.reset();
    }
    if matches!(event, Event::Focus { .. }) || next.level != level {
        next.refresh_ticker();
    }
    if let Some(release) = released {
        actions.insert(0, release);
    }
    let undone = actions.contains(&Action::UndoDictation);
    actions.extend(next.repeat_undo(event, undone));
    actions = next.track_dictation(event, actions);
    if matches!(event, Event::Focus { .. }) {
        next.bar.event(event);
    }
    if matches!(event, Event::Speech { .. }) && !routed {
        next.bar.resolve(&actions);
    }
    fallen.append(&mut actions);
    (next, fallen, routed)
}

/// Records the focused window and shows the Guide notice when focus lands on an `app` guide context.
fn focus_changed(state: &mut State, event: &Event) -> Vec<Action> {
    let Event::Focus { app_id, title } = event else {
        return Vec::new();
    };
    let mut actions = Vec::new();
    let changed = state.focused_app_id != *app_id || state.focused_title != *title;
    state.focused_app_id.clone_from(app_id);
    state.focused_title.clone_from(title);
    if changed
        && focused_context(state).is_some_and(|context| context.guide_mode() == GuideMode::App)
        && let Ok(text) = tehuti_protocol::Text::new(GUIDE_APP_NOTICE.into())
    {
        actions.push(Action::Notice { text });
    }
    actions.extend(state.talk_notice());
    actions
}

fn route(mut state: State, event: &Event, plugin_active: bool) -> (State, Vec<Action>, bool) {
    if matches!(event, Event::Tick { .. }) {
        let actions = escape_chord(&mut state, event).unwrap_or_default();
        return (state, actions, false);
    }
    if matches!(event, Event::Focus { .. }) {
        let actions = focus_changed(&mut state, event);
        return (state, actions, false);
    }
    if menu_button_release(&mut state, event) {
        return (state, Vec::new(), false);
    }
    if let Some(actions) = escape_chord(&mut state, event) {
        return (state, actions, false);
    }
    if state.menu.is_some() {
        let _command = menu_input(&mut state, event);
        return (state, Vec::new(), false);
    }
    if let Some(actions) = state.record_action_input(event) {
        return (state, actions, false);
    }
    if talk_button(&state, event, plugin_active) {
        return (state, Vec::new(), false);
    }
    if let Some(actions) = columns_level(&state, event) {
        return (state, actions, false);
    }
    if state.passthrough() && matches!(event, Event::Button { .. }) {
        return (state, Vec::new(), false);
    }
    if let Some(actions) = mapped_confirm(&mut state, event) {
        return (state, actions, false);
    }
    if let Some((actions, routed)) = stick_modifier(&mut state, event, plugin_active) {
        return (state, actions, routed);
    }
    if !plugin_active && let Some(actions) = hold_key(&mut state, event) {
        return (state, actions, false);
    }
    if let Some(actions) = invoke_speech(&state, event) {
        return (state, actions, false);
    }
    if let Some(actions) = clipboard_speech(&state, event) {
        return (state, actions, false);
    }
    if plugin_active && matches!(event, Event::Button { .. } | Event::Speech { .. }) {
        return (state, Vec::new(), true);
    }
    let mappings = unclaimed(&state, event);
    let actions = dispatch_mappings(mappings, &mut state.confirmation);
    (state, actions, false)
}

fn mapped_confirm(state: &mut State, event: &Event) -> Option<Vec<Action>> {
    let action = global_layer(state, event)?;
    Some(if focused_maps(state, event) {
        hold_key(state, event).unwrap_or_else(|| context_actions(state, event))
    } else {
        vec![action]
    })
}

/// A push-to-talk button stops ahead of the columns level, global layer, stick modifiers and contexts.
fn talk_button(state: &State, event: &Event, plugin_active: bool) -> bool {
    matches!(
        event,
        Event::Button {
            name,
            state: button_state,
        } if matches!(
            ownership::owner(
                &state.ownership_view(plugin_active),
                *name,
                (*button_state).into(),
            ),
            ownership::Owner::Talk(_)
        )
    )
}

/// Speech meets the built-in `invoke` verb ahead of plugin verbs and context phrases;
/// its words snap to the focused and global contexts' invoke words.
fn invoke_speech(state: &State, event: &Event) -> Option<Vec<Action>> {
    let Event::Speech { text: transcript } = event else {
        return None;
    };
    let known = [focused_context(state), global_context(state)]
        .into_iter()
        .flatten()
        .flat_map(|context| context.invoke_words().iter().map(String::as_str))
        .chain(
            state
                .plugin_invoke_words
                .iter()
                .flat_map(|(_, words)| words.iter().map(String::as_str)),
        );
    let typed = invoke::slash_command(transcript.as_str(), known)?;
    tehuti_protocol::Text::new(typed)
        .ok()
        .map(|slash| vec![Action::Text { text: slash }])
}

fn clipboard_speech(state: &State, event: &Event) -> Option<Vec<Action>> {
    let Event::Speech { text } = event else {
        return None;
    };
    let verb = clipboard::ClipboardVerb::parse(text.as_str())?;
    Some(state.clipboard_actions(verb))
}

const NO_MAPPING_NOTICE: &str = "NO SPEECH MAPPING";

/// Whether a phrase maps to nothing in the focused or global context, so it
/// dictates or shows the no-mapping notice.
///
/// A mapping, built-in or fuzzy match takes the phrase; an empty phrase is no utterance.
#[must_use]
pub fn speech_falls_through(state: &State, phrase: &str) -> bool {
    if phrase.trim().is_empty()
        || !phrases::phrase_reaches_contexts(phrase)
        || default_speech(state, phrase).is_some()
        || (update::parse_phrase(phrase).is_some() && !state.context_maps_speech(phrase))
    {
        return false;
    }
    let focused = focused_context(state);
    let global = global_context(state);
    if [focused, global]
        .into_iter()
        .flatten()
        .any(|context| maps_phrase(context, phrase))
    {
        return false;
    }
    let Some(action) = route_speech(focused, global, phrase) else {
        return false;
    };
    if let Action::Notice { text } = &action {
        text.as_str() == NO_MAPPING_NOTICE
    } else {
        [focused, global]
            .into_iter()
            .flatten()
            .any(|context| context.unmatched_speech_action(phrase).as_ref() == Some(&action))
    }
}

/// The mapped phrases a model may choose from for a phrase that matches nothing.
///
/// These are the focused and global contexts' phrases, once each. `None` when a
/// mapping, built-in or fuzzy match takes the phrase.
#[must_use]
pub fn unmatched_speech_commands(state: &State, phrase: &str) -> Option<Vec<String>> {
    if !speech_falls_through(state, phrase) {
        return None;
    }
    let focused = focused_context(state);
    let global = global_context(state);
    let mut commands: Vec<String> = Vec::new();
    for context in [focused, global].into_iter().flatten() {
        for (_, candidate) in context.speech_candidates() {
            let mapped = candidate.phrase.to_owned();
            if !commands.contains(&mapped) {
                commands.push(mapped);
            }
        }
    }
    commands.sort();
    (!commands.is_empty()).then_some(commands)
}

/// Exact matches, built-in close, folded matches, plurals, prefix rules and fuzzy matches
/// precede default layout phrases and unmatched dictation.
fn route_speech(focused: Option<&Context>, global: Option<&Context>, phrase: &str) -> Option<Action> {
    mapped_speech(focused, global, phrase)
        .or_else(|| focused.and_then(|context| context.unmatched_speech_action(phrase)))
        .or_else(|| global.and_then(|context| context.unmatched_speech_action(phrase)))
        .or_else(no_mapping_notice)
}

fn route_dictated_speech(state: &State, phrase: &str) -> Option<Mapping> {
    let focused = focused_context(state);
    let global = global_context(state);
    let marks = dictation::ContextMarks {
        terminal: state.marked_terminal(),
        single_line: focused
            .and_then(|context| context.keyboard().single_line)
            .unwrap_or(false),
    };
    let dictate = |context: &Context| {
        let _today = context.unmatched_speech_action(phrase)?;
        tehuti_protocol::Text::new(dictation::typed(phrase, state.dictation_field, marks))
            .ok()
            .map(|text| Action::Text { text })
    };
    if let Some((verb, action)) = mapped_speech_match(focused, global, phrase) {
        let label = focused
            .into_iter()
            .chain(global)
            .find_map(|context| context.phrase_confirmation(&verb))
            .flatten();
        return Some(Mapping::new(action, label.map(str::to_owned), true));
    }
    focused
        .and_then(dictate)
        .or_else(|| global.and_then(dictate))
        .or_else(no_mapping_notice)
        .map(Mapping::Run)
}

fn mapped_speech(focused: Option<&Context>, global: Option<&Context>, phrase: &str) -> Option<Action> {
    mapped_speech_match(focused, global, phrase).map(|(_, action)| action)
}

fn mapped_speech_match(
    focused: Option<&Context>,
    global: Option<&Context>,
    phrase: &str,
) -> Option<(String, Action)> {
    let builtin = |action| (tehuti_protocol::normalize_phrase(phrase), action);
    focused
        .and_then(|context| context.mapped_speech_match(phrase))
        .or_else(|| global.and_then(|context| context.mapped_speech_match(phrase)))
        .or_else(|| {
            phrases::CLOSE
                .matches(&tehuti_protocol::normalize_phrase(phrase))
                .then(|| builtin(Action::Close))
        })
        .or_else(|| focused.and_then(|context| context.folded_speech_match(phrase)))
        .or_else(|| global.and_then(|context| context.folded_speech_match(phrase)))
        .or_else(|| focused.and_then(|context| context.plural_speech_match(phrase)))
        .or_else(|| global.and_then(|context| context.plural_speech_match(phrase)))
        .or_else(|| prefix_speech_match(focused, global, phrase))
        .or_else(|| {
            fuzzy_speech_match(focused, global, phrase)
                .map(|matched| (tehuti_protocol::normalize_phrase(&matched.phrase), matched.action))
        })
        .or_else(|| layout_phrases::parse(phrase).map(|action| builtin(Action::Layout { action })))
}

fn no_mapping_notice() -> Option<Action> {
    tehuti_protocol::Text::new(NO_MAPPING_NOTICE.into())
        .ok()
        .map(|notice| Action::Notice { text: notice })
}

/// The `text_after` rule of the focused context, else of the global one.
fn prefix_speech_match(
    focused: Option<&Context>,
    global: Option<&Context>,
    phrase: &str,
) -> Option<(String, Action)> {
    focused
        .and_then(|context| context.prefix_speech_match(phrase))
        .or_else(|| global.and_then(|context| context.prefix_speech_match(phrase)))
        .flatten()
}

/// Whether a context maps the phrase exactly, folded or by plural.
fn maps_phrase(context: &Context, phrase: &str) -> bool {
    context.mapped_speech_action(phrase).is_some()
        || context.folded_speech_action(phrase).is_some()
        || context.plural_speech_action(phrase).is_some()
}

fn default_speech(state: &State, phrase: &str) -> Option<command_overlay::EntryAction> {
    use command_overlay::EntryAction;
    let action = phrases::Playback::parse(phrase)
        .map(EntryAction::Playback)
        .or_else(|| quick_info::from_phrase(phrase).map(EntryAction::ShowInfo))?;
    let mapped = [focused_context(state), global_context(state)]
        .into_iter()
        .flatten()
        .any(|context| maps_phrase(context, phrase));
    (!mapped).then_some(action)
}

fn words_to_type(phrase: &str) -> Option<&str> {
    phrases::TYPE
        .literal_remainder(phrase.trim())?
        .strip_prefix(char::is_whitespace)
}

fn spoken_key_actions(state: &State, event: &Event) -> Option<Vec<Action>> {
    let Event::Speech { text } = event else {
        return None;
    };
    if [focused_context(state), global_context(state)]
        .into_iter()
        .flatten()
        .any(|context| maps_phrase(context, text.as_str()))
    {
        return None;
    }
    if let Some(actions) = spoken_keys::actions(text.as_str()) {
        return Some(actions);
    }
    let tail = words_to_type(text.as_str())?;
    if let Some(action) = focused_context(state)
        .and_then(|context| context.prefix_speech_action(text.as_str()))
        .or_else(|| global_context(state).and_then(|context| context.prefix_speech_action(text.as_str())))
    {
        return action.map(|action| vec![action]);
    }
    tehuti_protocol::Text::new(format!("{} ", tail.trim()))
        .ok()
        .map(|typed| vec![Action::Text { text: typed }])
}

/// Whether the focused context maps the pressed button, which then replaces the global layer.
fn focused_maps(state: &State, event: &Event) -> bool {
    let Event::Button { name, .. } = event else {
        return false;
    };
    focused_context(state).is_some_and(|context| context.action_for(*name).is_some())
}

/// A face button named by `[sticks]` `with` gates stick mappings while held; a tap
/// without a stick move fires its own action on release, as press and release.
fn stick_modifier(state: &mut State, event: &Event, plugin_active: bool) -> Option<(Vec<Action>, bool)> {
    let Event::Button { name, state: button } = event else {
        return None;
    };
    if state.sticks.replaying() {
        return None;
    }
    match button {
        ButtonState::Pressed => {
            if !focused_context(state).is_some_and(|context| context.stick_modifier(*name)) {
                return None;
            }
            state.sticks.press_modifier(*name);
            state.refresh_ticker();
            Some((Vec::new(), false))
        }
        ButtonState::Released => {
            if !state.sticks.holds(*name) {
                return None;
            }
            let tapped = state.sticks.release_modifier(*name);
            state.refresh_ticker();
            if !tapped {
                return Some((Vec::new(), false));
            }
            state.sticks.set_replaying(true);
            let press = Event::Button {
                name: *name,
                state: ButtonState::Pressed,
            };
            let (mut next, mut actions, routed) = route(core::mem::take(state), &press, plugin_active);
            next.sticks.set_replaying(false);
            actions.extend(next.release_held_button(*name));
            *state = next;
            Some((actions, routed))
        }
    }
}

/// A `hold = true` mapping presses its key until the button's release.
fn hold_key(state: &mut State, event: &Event) -> Option<Vec<Action>> {
    let Event::Button {
        name,
        state: ButtonState::Pressed,
    } = event
    else {
        return None;
    };
    if state.push_to_talk(*name) {
        return None;
    }
    let key = focused_context(state)
        .filter(|context| context.action_for(*name).is_some())
        .or_else(|| global_context(state))
        .and_then(|context| context.held_key_for(*name))?;
    if state.held_keys.iter().any(|(held, _)| held == name) {
        return Some(Vec::new());
    }
    let already_down = state.held_keys.iter().any(|(_, other)| *other == key);
    state.held_keys.push((*name, key));
    Some(if already_down {
        Vec::new()
    } else {
        vec![Action::KeyDown { key }]
    })
}

/// The global confirm default; a focused mapping of its position replaces it.
fn global_layer(state: &State, event: &Event) -> Option<Action> {
    match *event {
        Event::Button {
            name,
            state: ButtonState::Pressed,
        } if name == state.pad_family.button(pad::Role::Confirm) => Some(Action::Key {
            key: KeyName::Enter,
            mods: Vec::new(),
        }),
        Event::Button { .. } | Event::Focus { .. } | Event::Tick { .. } | Event::Speech { .. } => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Confirmation {
    action: Action,
    label: String,
    spoken: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Mapping {
    Run(Action),
    Ask(Confirmation),
}

impl Mapping {
    fn new(action: Action, label: Option<String>, spoken: bool) -> Self {
        match label {
            Some(label) => Self::Ask(Confirmation {
                action,
                label,
                spoken,
            }),
            None => Self::Run(action),
        }
    }

    fn dispatch(self, confirmation: &mut Option<Confirmation>) -> Option<Action> {
        match self {
            Self::Run(action) => Some(action),
            Self::Ask(request) => {
                *confirmation = Some(request);
                None
            }
        }
    }
}

fn context_actions(state: &mut State, event: &Event) -> Vec<Action> {
    dispatch_mappings(active_context(state, event), &mut state.confirmation)
}

fn dispatch_mappings(
    mappings: impl IntoIterator<Item = Mapping>,
    confirmation: &mut Option<Confirmation>,
) -> Vec<Action> {
    mappings
        .into_iter()
        .filter_map(|mapping| mapping.dispatch(confirmation))
        .collect()
}

fn unclaimed(state: &State, event: &Event) -> Vec<Mapping> {
    spoken_key_actions(state, event).map_or_else(
        || active_context(state, event).into_iter().collect(),
        |actions| actions.into_iter().map(Mapping::Run).collect(),
    )
}

fn active_context(state: &State, event: &Event) -> Option<Mapping> {
    if let Event::Speech { text } = event {
        if text.as_str().trim().is_empty() {
            return None;
        }
        let phrase = text.as_str();
        if phrases::taken_before_contexts(phrase)
            || (update::parse_phrase(phrase).is_some() && !state.context_maps_speech(phrase))
            || default_speech(state, phrase).is_some()
        {
            return None;
        }
        if state.level == Level::App {
            let normalized = tehuti_protocol::normalize_phrase(phrase);
            let button = if phrases::TAB_LEFT.matches(&normalized) {
                Some(ButtonName::LeftBumper)
            } else if phrases::TAB_RIGHT.matches(&normalized) {
                Some(ButtonName::RightBumper)
            } else {
                None
            };
            if let Some(name) = button {
                return (!state.passthrough())
                    .then(|| {
                        active_context(
                            state,
                            &Event::Button {
                                name,
                                state: ButtonState::Pressed,
                            },
                        )
                    })
                    .flatten();
            }
        }
        if state.level == Level::App && unit_verbs::is_scratch_that(phrase) {
            return Some(Mapping::Run(Action::UndoDictation));
        }
        return route_dictated_speech(state, phrase);
    }
    let Event::Button {
        name,
        state: ButtonState::Pressed,
    } = event
    else {
        return None;
    };
    let focused = focused_context(state);
    let context = focused
        .filter(|context| context.action_for(*name).is_some())
        .or_else(|| global_context(state))?;
    let action = context.action_for(*name)?;
    let label = button_confirmation(focused, context, *name, &action);
    Some(Mapping::new(action, label, false))
}

fn button_confirmation(
    focused: Option<&Context>,
    context: &Context,
    name: ButtonName,
    action: &Action,
) -> Option<String> {
    context.confirm_button(name).then(|| {
        focused
            .and_then(|active| active.ticker_button(name))
            .or_else(|| context.ticker_button(name))
            .or_else(|| ticker::key_name(context, action))
            .map_or_else(|| ticker::action_text(action), str::to_owned)
    })
}

/// The phrase `phrase` matches only fuzzily, under the focused context's `fuzzy`
/// threshold or else the global one; `None` when an exact mapping exists or fuzzy matching is off.
fn fuzzy_speech_match(
    focused: Option<&Context>,
    global: Option<&Context>,
    phrase: &str,
) -> Option<tehuti_protocol::FuzzyMatch> {
    if phrase.trim().is_empty()
        || focused
            .into_iter()
            .chain(global)
            .any(|context| maps_phrase(context, phrase))
    {
        return None;
    }
    let threshold = focused
        .and_then(|context| context.speech_matching().fuzzy)
        .or_else(|| global.and_then(|context| context.speech_matching().fuzzy))
        .unwrap_or(tehuti_protocol::Fuzziness::OFF);
    let mut seen = std::collections::HashSet::new();
    let candidates: Vec<_> = focused
        .into_iter()
        .chain(global.filter(|global| focused.is_none_or(|focused| !core::ptr::eq(*global, focused))))
        .flat_map(Context::speech_candidates)
        .filter(|(normalized, _)| seen.insert(*normalized))
        .map(|(_, candidate)| candidate)
        .collect();
    tehuti_protocol::best_match(phrase, candidates, threshold)
}

/// App id of the global context, whose mappings apply wherever the focused context has none.
pub const GLOBAL_APP_ID: &str = "*";

#[derive(Debug, Clone, Copy)]
pub struct AppIdentity<'name> {
    written: &'name str,
    key: Option<&'name str>,
}

impl<'name> AppIdentity<'name> {
    #[must_use]
    pub fn new(written: &'name str) -> Self {
        let key = written.strip_suffix(".desktop").unwrap_or(written);
        Self {
            written,
            key: match key {
                "" | GLOBAL_APP_ID => None,
                _ => Some(key),
            },
        }
    }

    #[must_use]
    pub const fn as_written(self) -> &'name str {
        self.written
    }

    #[must_use]
    pub const fn key(self) -> Option<&'name str> {
        self.key
    }

    #[must_use]
    pub fn matches(self, other: AppIdentity<'_>) -> bool {
        self.key.is_some() && self.key == other.key
    }

    #[must_use]
    pub fn find_in(self, names: &[String]) -> Option<&str> {
        names
            .iter()
            .map(String::as_str)
            .find(|name| self.matches(AppIdentity::new(name)))
    }
}

#[must_use]
pub fn untitled_context<'contexts>(
    contexts: &'contexts [Context],
    app_id: &str,
) -> Option<&'contexts Context> {
    let app = AppIdentity::new(app_id);
    contexts
        .iter()
        .find(|context| app.matches(AppIdentity::new(context.app_id())) && context.title_match().is_none())
}

/// Window context selection follows `docs/contexts.md`.
#[must_use]
pub fn own_context<'contexts>(
    contexts: &'contexts [Context],
    app_id: &str,
    title: &str,
) -> Option<&'contexts Context> {
    let app = AppIdentity::new(app_id);
    select_title_match(
        contexts
            .iter()
            .filter(|context| app.matches(AppIdentity::new(context.app_id())))
            .map(|context| (context.title_match(), context)),
        title,
    )
}

fn select_title_match<'a, T>(
    candidates: impl Iterator<Item = (&'a tehuti_protocol::TitleMatch, T)>,
    title: &str,
) -> Option<T> {
    candidates
        .filter_map(|(matcher, value)| Some((value, matcher.priority(title)?)))
        .min_by_key(|(_, priority)| core::cmp::Reverse(*priority))
        .map(|(value, _)| value)
}

fn focused_context(state: &State) -> Option<&Context> {
    state.own_focused_context().or_else(|| {
        let (app_id, ancestors) = state.context_ancestors.as_ref()?;
        if app_id != &state.focused_app_id {
            return None;
        }
        ancestors
            .iter()
            .find_map(|ancestor| untitled_context(&state.contexts, ancestor))
    })
}

fn global_context(state: &State) -> Option<&Context> {
    state
        .contexts
        .iter()
        .find(|context| context.app_id() == GLOBAL_APP_ID)
}

/// The built-in tiling action for a button at the columns level, if any.
const fn columns_level_action(button: ButtonName) -> Option<LayoutAction> {
    match button {
        ButtonName::LeftBumper => Some(LayoutAction::FocusColumnLeft),
        ButtonName::RightBumper => Some(LayoutAction::FocusColumnRight),
        ButtonName::LeftTrigger => Some(LayoutAction::FocusWorkspaceUp),
        ButtonName::RightTrigger => Some(LayoutAction::FocusWorkspaceDown),
        ButtonName::LeftStick => Some(LayoutAction::SwitchPresetColumnWidth),
        ButtonName::RightStick => Some(LayoutAction::ToggleFullscreen),
        ButtonName::South
        | ButtonName::East
        | ButtonName::North
        | ButtonName::West
        | ButtonName::Select
        | ButtonName::Record
        | ButtonName::Start
        | ButtonName::Guide
        | ButtonName::DpadUp
        | ButtonName::DpadDown
        | ButtonName::DpadLeft
        | ButtonName::DpadRight
        | ButtonName::Paddle1
        | ButtonName::Paddle2
        | ButtonName::Paddle3
        | ButtonName::PadCode(_)
        | ButtonName::Paddle4 => None,
    }
}

/// At the columns level the shoulders, triggers and stick clicks drive the layout and never reach the app.
fn columns_level(state: &State, event: &Event) -> Option<Vec<Action>> {
    let Event::Button { name, state: button } = event else {
        return None;
    };
    if state.level != Level::Columns {
        return None;
    }
    let action = columns_level_action(*name)?;
    Some(match button {
        ButtonState::Pressed => vec![Action::Layout { action }],
        ButtonState::Released => Vec::new(),
    })
}

fn menu_button_release(state: &mut State, event: &Event) -> bool {
    if state.menu.is_none()
        && let Event::Button { name, state: button } = event
        && state.menu_buttons.contains(name)
    {
        if *button == ButtonState::Released {
            state.menu_buttons.retain(|held| held != name);
        }
        return true;
    }
    false
}

fn menu_input(state: &mut State, event: &Event) -> Option<menu::Command> {
    if let Event::Button { name, state: button } = event
        && *name != ButtonName::Start
    {
        match button {
            ButtonState::Pressed if !state.menu_buttons.contains(name) => {
                state.menu_buttons.push(*name);
            }
            ButtonState::Released => state.menu_buttons.retain(|held| held != name),
            ButtonState::Pressed => {}
        }
    }
    menu::handle(&mut state.menu, event)
}

fn guide_button(state: &mut State, button_state: ButtonState) {
    // In "app" mode Guide belongs to the application; only the escape chord still watches it.
    let ours = state.guide_mode() != GuideMode::App;
    match button_state {
        ButtonState::Pressed if !ours => {
            let _held = state.guide_held.get_or_insert(core::time::Duration::ZERO);
        }
        ButtonState::Released if !ours => state.guide_held = None,
        ButtonState::Pressed => {
            if state.menu.take().is_some() {
                state.guide_tap = None;
                state.guide_preview = None;
            } else if state.guide_held.is_none() {
                state.guide_tap = (!state.start_held).then_some(core::time::Duration::ZERO);
                state.guide_preview = (!state.start_held).then_some(guide_preview::Preview::Held);
            }
            let _held = state.guide_held.get_or_insert(core::time::Duration::ZERO);
        }
        ButtonState::Released => {
            state.guide_held = None;
            let tapped = state
                .guide_tap
                .take()
                .is_some_and(|elapsed| elapsed < GUIDE_TAP_WINDOW);
            if tapped {
                switch_level(state);
            }
            if let Some(preview @ guide_preview::Preview::Held) = state.guide_preview {
                state.guide_preview = Some(preview.release(tapped));
            }
        }
    }
}

/// Guide with the d-pad: at the app level it focuses the neighbouring column or workspace, at the columns level it moves
/// the focused column.
const fn guide_dpad_action(level: Level, name: ButtonName) -> Option<LayoutAction> {
    match (level, name) {
        (Level::App, ButtonName::DpadUp) => Some(LayoutAction::FocusWorkspaceUp),
        (Level::App, ButtonName::DpadDown) => Some(LayoutAction::FocusWorkspaceDown),
        (Level::App, ButtonName::DpadLeft) => Some(LayoutAction::FocusColumnLeft),
        (Level::App, ButtonName::DpadRight) => Some(LayoutAction::FocusColumnRight),
        (Level::Columns, ButtonName::DpadUp) => Some(LayoutAction::MoveColumnToWorkspaceUp),
        (Level::Columns, ButtonName::DpadDown) => Some(LayoutAction::MoveColumnToWorkspaceDown),
        (Level::Columns, ButtonName::DpadLeft) => Some(LayoutAction::MoveColumnLeft),
        (Level::Columns, ButtonName::DpadRight) => Some(LayoutAction::MoveColumnRight),
        (
            Level::App | Level::Columns,
            ButtonName::South
            | ButtonName::East
            | ButtonName::North
            | ButtonName::West
            | ButtonName::LeftBumper
            | ButtonName::RightBumper
            | ButtonName::LeftTrigger
            | ButtonName::RightTrigger
            | ButtonName::Select
            | ButtonName::Record
            | ButtonName::Start
            | ButtonName::Guide
            | ButtonName::LeftStick
            | ButtonName::RightStick
            | ButtonName::Paddle1
            | ButtonName::Paddle2
            | ButtonName::Paddle3
            | ButtonName::PadCode(_)
            | ButtonName::Paddle4,
        ) => None,
    }
}

fn guide_workspace(level: Level, name: ButtonName) -> Vec<Action> {
    guide_dpad_action(level, name)
        .map(|action| Action::Layout { action })
        .into_iter()
        .collect()
}

/// A d-pad button in a Guide chord: one move per press, and its release stays in the chord even after Guide is up.
fn guide_dpad(state: &mut State, name: ButtonName, button: ButtonState) -> Vec<Action> {
    state.guide_tap = None;
    match button {
        ButtonState::Pressed if !state.chord_buttons.contains(&name) => {
            state.chord_buttons.push(name);
            guide_workspace(state.level, name)
        }
        ButtonState::Pressed => Vec::new(),
        ButtonState::Released => {
            state.chord_buttons.retain(|held| *held != name);
            Vec::new()
        }
    }
}

const fn switch_level(state: &mut State) {
    state.level = state.level.toggled();
    state.bar.set_level(state.level);
}

/// A face button in a Guide chord: cancels Guide tap/menu, closes the Guide preview and keeps its release in the
/// chord. A pick in the window after a Guide tap undoes the tap's level switch, since the tap was the chord's Guide.
fn guide_face_chord(state: &mut State, name: ButtonName, button: ButtonState) -> Vec<Action> {
    state.guide_tap = None;
    match button {
        ButtonState::Pressed if !state.chord_buttons.contains(&name) => {
            state.chord_buttons.push(name);
            if let Some(guide_preview::Preview::Window {
                level_switched: true, ..
            }) = state.guide_preview.take()
            {
                switch_level(state);
            }
            Vec::new()
        }
        ButtonState::Pressed => Vec::new(),
        ButtonState::Released => {
            state.chord_buttons.retain(|held| *held != name);
            Vec::new()
        }
    }
}

fn escape_chord(state: &mut State, event: &Event) -> Option<Vec<Action>> {
    match event {
        Event::Button {
            name,
            state: button_state,
        } => {
            state.hide_guide_preview_on(event);
            let chord = state.chord_owner(*name, (*button_state).into());
            match chord {
                Some(ownership::Why::EscapeChord) => {
                    guide_button(state, *button_state);
                    Some(Vec::new())
                }
                Some(ownership::Why::GuideDpadChord) => Some(guide_dpad(state, *name, *button_state)),
                Some(ownership::Why::GuideFaceChord) => Some(guide_face_chord(state, *name, *button_state)),
                _ if *name == ButtonName::Start => {
                    state.start_held = *button_state == ButtonState::Pressed;
                    if state.start_held {
                        state.start_in_chord |= state.guide_held.is_some();
                    } else {
                        state.start_in_chord = false;
                    }
                    if state.guide_held.is_some() {
                        state.guide_tap = None;
                    }
                    if let Some(held) = &mut state.guide_held {
                        *held = core::time::Duration::ZERO;
                    }
                    (chord == Some(ownership::Why::ChordStart)).then(Vec::new)
                }
                _ => None,
            }
        }
        Event::Tick { elapsed } => {
            if let Some(tap) = &mut state.guide_tap {
                *tap = tap.saturating_add(*elapsed);
            }
            state.guide_preview = state.guide_preview.and_then(|preview| preview.ticked(*elapsed));
            if !state.start_held && state.guide_tap.is_some_and(|held| held >= GUIDE_TAP_WINDOW) {
                state.guide_tap = None;
                state.guide_preview = None;
                state.menu = Some(state.new_menu());
            }
            if state.start_held
                && let Some(held) = &mut state.guide_held
            {
                *held = held.saturating_add(*elapsed);
                if *held >= core::time::Duration::from_secs(3) {
                    state.guide_held = None;
                    return Some(vec![Action::Quit]);
                }
            }
            Some(Vec::new())
        }
        Event::Focus { .. } | Event::Speech { .. } => None,
    }
}

pub mod dictation;
pub mod invoke;
pub mod secret;
pub mod secret_flow;
pub mod secret_search;
pub mod secret_test_store;
pub mod shadowing;
pub mod sound;
pub mod speech;
pub mod tool_words;
pub mod unit_verbs;
pub mod update;
pub mod verbs;

pub mod plugin;

pub mod dispatch;
pub use dispatch::preview::{
    SpeechCommand, SpeechContext, SpeechOutcome, SpeechPreview, context_phrase_runs, preview_speech,
};
pub use dispatch::transcript::Said;

pub mod tiles;

pub mod controller;

pub mod windows;

pub mod layout;
pub mod layout_phrases;
pub mod layout_trace;

pub mod audio_source;
pub mod bar;
pub mod bar_corner;
pub mod guide_preview;
pub mod overlay;
pub mod ownership;
pub mod pad;
pub mod quick_info;
pub mod ticker;
pub mod vpad;

pub mod keyboard;
pub mod menu;

pub mod choice;
pub mod choice_list;
pub mod clipboard;
pub mod command_overlay;
pub mod desktop;

pub mod phrases;
pub use phrases::phrase_reaches_contexts;
mod spoken_keys;

pub mod adjuster;
pub mod launcher;

pub mod stick_actions;
pub mod tap_hold;

#[cfg(test)]
#[test]
fn speech_route_reads_the_phrase_table() {
    let context = tehuti_protocol::parse_context(
        "app_id = '*'\n[speech]\n'Öffne notes' = { notify = 'context took it' }",
    )
    .unwrap();
    let event = Event::Speech {
        text: tehuti_protocol::Text::new("Öffne notes".into()).unwrap(),
    };
    let (_, actions) = step(State::with_contexts(vec![context]), &event);
    assert!(
        actions.is_empty(),
        "the test launcher verb precedes the context: {actions:?}"
    );
    assert!(!speech_falls_through(&State::default(), "Öffne notes"));
}

#[cfg(test)]
#[test]
fn phrase_table_matches_non_ascii_letters_in_any_case() {
    use unit_verbs::{DestinationKind, LauncherRequest, launcher_request};
    for word in ["öffne", "ÖFFNE", "Öffne", "O\u{308}ffne"] {
        assert_eq!(
            launcher_request(&format!("{word} Papier")),
            Some(LauncherRequest {
                kind: DestinationKind::Application,
                query: "papier".into()
            }),
            "{word}"
        );
    }
}
