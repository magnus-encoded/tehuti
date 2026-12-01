//! Event routing order: one input in, the next effects out.
//!
//! The compositor answers each query effect with its reply input and sends
//! [`Input::Resume`] after other effects until [`State::busy`] drops back to
//! the depth it started at. Effects may re-enter with a new top-level input;
//! that input runs in its own frame above the waiting one.

use crate::overlay::{Overlay, STACK};
use core::time::Duration;
use std::collections::VecDeque;

use tehuti_protocol::{Action, ButtonName, ButtonState, Event, Permission};

mod input_settings;
pub use crate::pad::Origin;
pub use input_settings::{
    CONTROLLER_ROW, CONTROLLER_SETTINGS_ROW, ControllerChoice, ControllerInfo, DEADZONE_STEPS,
    DEFAULT_DEADZONE, InputSettings, MICROPHONE_ROW, MicKind, Microphone, MicrophoneChoice, PadKind,
    REMOTE_ROW, RelayState, TALK_OPTIONS,
};

mod settings;
pub use settings::{Category, OPEN_PHRASE as OPEN_SETTINGS_PHRASE, Page, Settings};

mod adjustment;
use adjustment::{adjuster_effect, adjuster_input, adjuster_phrase, adjuster_sticks, remember_adjuster};

mod sound;
use sound::{apply_microphone_mute, apply_mute, apply_output_selected, sound_chord, sound_phrase};

mod mouse;
pub use mouse::{PointerButton, Sticks};

use crate::plugin::{Rejection, RequestKey};
use crate::speech::{SpeechEffect, SpeechFailure, SpeechInput, SpeechState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Menu(crate::menu::Command),
    Launcher(Box<crate::launcher::Launcher>),
    /// Closes the session-start invitation once a window exists.
    CloseInvitation,
    Volume(Option<u8>),
    /// Reply to [`Effect::SetMute`] or [`Effect::ToggleMute`]: whether the sink is muted.
    AudioMuted(Option<bool>),
    /// Reply to [`Effect::SetMicrophoneMute`] or [`Effect::ToggleMicrophoneMute`].
    MicrophoneMuted(Option<bool>),
    /// Reply to [`Effect::NextAudioOutput`] or [`Effect::SelectAudioOutput`].
    AudioOutputSelected(Result<crate::sound::AudioOutput, String>),
    /// Hardware brightness reading, or `None` when a read or write fails.
    Brightness(Option<u8>),
    /// Reply to [`Effect::ReadWindowSize`]: the focused window's size in millionths of the screen.
    WindowSize(Option<u32>),
    Adjusters(Vec<(usize, tehuti_protocol::Adjuster)>),
    PluginToggles(Vec<(usize, tehuti_protocol::Toggle)>),
    ChoiceList(crate::choice_list::Slots),
    /// Opens the shared choice overlay; its outcome stays readable through [`State::choice`].
    Choice(Box<crate::choice::Choice>),
    DisplayModes {
        modes: Vec<String>,
        current: usize,
    },
    ModeApplied(Option<usize>),
    WallpaperSaved(usize),
    DisplayScale(core::num::NonZeroU32),
    BarFont(crate::bar::Font),
    ModalityLog(bool),
    Wallpapers {
        names: Vec<String>,
        locked: Vec<bool>,
        current: usize,
    },
    /// The connected pads and their labels, in device path order.
    Controllers(Vec<ControllerInfo>),
    ControllerBindings(std::collections::BTreeMap<String, ButtonName>),
    /// The saved stick deadzones by pad id, in thousandths.
    ControllerDeadzones(std::collections::BTreeMap<String, u16>),
    /// The saved stick rest offsets by pad id: X, Y, right X, right Y, in thousandths of half travel.
    ControllerRecentres(std::collections::BTreeMap<String, [i16; 4]>),
    ActiveController(String),
    /// Reply to [`Effect::ListMicrophones`]: the capture sources found.
    Microphones(Vec<Microphone>),
    /// Reply to [`Effect::ListRemoteHosts`]: the online hosts that could send a microphone.
    RemoteHosts(Vec<String>),
    /// The saved input choices, read at startup.
    InputChoices {
        controller: ControllerChoice,
        microphone: MicrophoneChoice,
        disabled_controllers: Vec<String>,
        disabled_microphones: Vec<String>,
    },
    /// Elapsed wall time since the previous tick.
    Tick {
        elapsed: Duration,
    },
    /// An event with elapsed time for its leading tick; Focus queries time after routing.
    Event {
        event: Event,
        elapsed: Duration,
    },
    /// Reply to [`Effect::ReadClock`].
    ClockRead(Duration),
    /// Metadata for the same focused surface and application.
    FocusTitle {
        app_id: Option<String>,
        title: String,
    },
    Speech(SpeechInput),
    PluginReply {
        key: RequestKey,
        result: Result<Vec<Action>, String>,
    },
    /// A plugin completed the request itself: no actions and no fallback.
    PluginHandled {
        key: RequestKey,
    },
    PluginExited {
        plugin: usize,
    },
    /// A committed text-input enable denotes a new field, even on the same surface.
    TextField {
        active: bool,
        changed: bool,
        kind: crate::keyboard::FieldKind,
    },
    ControllerDisconnected,
    /// The focused window, or the one a focus gap left, is closing.
    FocusedWindowClosed,
    /// Whether the compositor currently presents a pending secret confirmation.
    SecretPrompt(bool),
    Sticks(Sticks),
    /// Reply to [`Effect::QueryPlugin`].
    PluginActive(bool),
    /// Reply to [`Effect::DispatchPlugin`].
    PluginRequest(Option<(RequestKey, Vec<Permission>)>),
    /// Reply to [`Effect::Supervise`]: the plugins that exited.
    Supervised(Vec<usize>),
    /// Reply to [`Effect::ConfirmSecret`]: whether the confirmation consumed the button.
    SecretConfirmation(bool),
    /// Reply to [`Effect::SpeechCommand`]: whether the sidecar accepted it.
    SpeechSent(bool),
    /// Reply to [`Effect::PollSpeech`].
    SpeechPolled(Vec<SpeechInput>),
    /// Release and fallback versions read from disk or `tehuti-update --check`.
    ReleaseInfo(crate::update::ReleaseInfo),
    /// Repeated failed starts detected; offer rollback when a previous version exists.
    OfferRollback,
    /// Completion of `tehuti-update` or `tehuti-update --rollback`.
    UpdateFinished(crate::update::Outcome),
    /// Continues the waiting frame after effects without a reply.
    Resume,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    ChooseLauncher(usize),
    /// A launcher use ended; the compositor logs it.
    LauncherUsed(crate::launcher::Usage),
    OpenLauncher(crate::unit_verbs::LauncherRequest),
    AdjusterValue {
        plugin: usize,
        name: String,
        value: i32,
        finished: bool,
    },
    /// A built-in or plugin mode toggle changed state.
    ModeToggleChanged {
        owner: crate::toggles::Owner,
        name: String,
        active: bool,
    },
    ReadVolume,
    /// Query: read hardware brightness percentage. Reply [`Input::Brightness`].
    ReadBrightness,
    /// Query: read the focused window's size. Reply [`Input::WindowSize`].
    ReadWindowSize(crate::adjuster::SizeAxis),
    /// Sets the focused window's size to a fraction of the screen, in millionths.
    SetWindowSize {
        axis: crate::adjuster::SizeAxis,
        millionths: u32,
    },
    SetVolume(u8),
    /// Sets default audio sink mute state ("mute" / "unmute").
    SetMute(bool),
    /// Toggles default audio sink mute (`Guide + West`).
    ToggleMute,
    /// Sets default audio source mute state ("microphone mute" / "microphone on").
    SetMicrophoneMute(bool),
    /// Toggles default audio source mute (`Guide + North`).
    ToggleMicrophoneMute,
    /// Cycles to the next audio output (`Guide + East`).
    NextAudioOutput,
    /// Switches to the audio output matching a spoken name ("speaker <name>").
    SelectAudioOutput(String),
    /// Sets hardware brightness to a clamped percentage.
    SetBrightness(u8),
    PasswordSpeechIgnored,
    /// Show the requested quick info notice (time, date or battery).
    ShowInfo(crate::quick_info::InfoItem),
    /// Dismiss an active quick info notice.
    DismissInfo,
    RunMenuCommand(crate::menu::Command),
    SettingsMode(usize),
    PersistMode(usize),
    SettingsScale(core::num::NonZeroU32),
    SettingsBarFont(crate::bar::Font),
    SettingsModalityLog(bool),
    WallpaperPreview(usize),
    WallpaperSave(usize),
    UnlockWallpapers,
    /// Routes pad input from the chosen controller only, until confirmed or reverted.
    SettingsController(ControllerChoice),
    PersistController(ControllerChoice),
    PersistControllerTalk(String, Option<ButtonName>),
    /// Saves the stick deadzone, in thousandths, of the pad with this key.
    PersistControllerDeadzone(String, u16),
    /// Measures where the pad's sticks rest now and keeps that as their centre.
    RecentreController(String),
    /// Saves the capture sources the speech sidecar records from.
    SettingsMicrophone(MicrophoneChoice),
    /// Whether the named pad drives Tehuti; the compositor saves it and gates the pad.
    SettingsControllerEnabled {
        name: String,
        enabled: bool,
    },
    /// Whether the named microphone is used; the compositor saves it for the speech sidecar.
    SettingsMicrophoneEnabled {
        name: String,
        enabled: bool,
    },
    /// Lists capture sources; the compositor answers later with [`Input::Microphones`].
    ListMicrophones,
    /// Lists hosts that could send a remote microphone; the compositor answers later with [`Input::RemoteHosts`].
    ListRemoteHosts,
    /// Connects the `AudioRelay` player to the host chosen in the Input page.
    ConnectRemoteMicrophone {
        host: String,
    },
    /// Relative motion in millionths of a logical pixel.
    MovePointer {
        x: i32,
        y: i32,
    },
    /// Continuous axis distances in millionths of a logical pixel.
    Scroll {
        x: i32,
        y: i32,
    },
    Click {
        button: PointerButton,
        pressed: bool,
    },
    MouseMode(bool),
    /// Query: sample time after Focus actions. Reply [`Input::ClockRead`].
    ReadClock,
    /// A missing or mismatched query reply aborted the waiting frame.
    InvalidReply,
    /// Query: is a plugin active for this event? Reply [`Input::PluginActive`].
    QueryPlugin(Event),
    /// Query: hand the event to plugins. Reply [`Input::PluginRequest`].
    DispatchPlugin {
        event: Event,
        route: bool,
    },
    /// Query: check plugin health. Reply [`Input::Supervised`].
    Supervise,
    /// Query: offer the confirm button to a pending secret confirmation. Reply [`Input::SecretConfirmation`].
    ConfirmSecret(ButtonState),
    /// Query: send a start or stop to the speech sidecar. Reply [`Input::SpeechSent`].
    SpeechCommand(SpeechEffect),
    /// Query: read speech sidecar output. Reply [`Input::SpeechPolled`].
    PollSpeech(Duration),
    /// Polls secret lookups, launchers and desktop entries.
    PollSources,
    /// Taps a key with modifiers in the focused client, from the on-screen keyboard.
    Chord(crate::keyboard::Chord),
    /// Records whether confirm is held.
    ConfirmPressed(bool),
    /// Invalidates secret confirmations for the old focus.
    ResetSecretFocus,
    /// A focus gap outlasted [`FOCUS_GAP_GRACE`], so focus on no window applies; for the log.
    FocusGapExpired,
    /// Carries out an action from routing.
    Apply(Action),
    /// Carries out a plugin decision or its fallback, unless quitting.
    PluginAction(Action),
    PluginRejected(Rejection),
    /// A transcript became speech; the compositor handles it as a new event.
    Handle(Event),
    SpeechFailed {
        session: u64,
        reason: SpeechFailure,
    },
    TranscriptReceived {
        session: u64,
        text: tehuti_protocol::Text,
        admitted: bool,
    },
    /// Speech routing outcome, for the log.
    SpeechRouted {
        text: tehuti_protocol::Text,
        first: Option<Action>,
        plugin: bool,
        /// The phrase the transcript matched only fuzzily, when that match routed it.
        fuzzy: Option<tehuti_protocol::FuzzyMatch>,
    },
    /// Runs `tehuti-update` after confirmation.
    ApplyUpdate,
    /// Runs `tehuti-update --rollback` after confirmation.
    ApplyRollback,
    /// Shows a short notice for an unavailable or already-running update action.
    UpdateNotice(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Task {
    ReadClock,
    Route(Event),
    Controller(Event),
    Supervise,
    ConfirmPressed(bool),
    ResetSecretFocus,
    ConfirmSecret(ButtonState, Event),
    Speech(SpeechInput),
    SpeechEffect(SpeechEffect),
    PluginExited(usize),
    PollSpeech(Duration),
    PollSources,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Await {
    ClockRead,
    PluginActive(Event),
    PluginRequest {
        event: Event,
        actions: Vec<Action>,
        route: bool,
        /// A stick-modifier tap's press, dispatched ahead of the release in `event`.
        press: Option<Event>,
    },
    Supervised,
    SecretConfirmation(Event),
    SpeechSent,
    SpeechPolled,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Frame {
    tasks: VecDeque<Task>,
    awaiting: Option<Await>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Takeback {
    #[default]
    Idle,
    Holding(Duration),
    Fired,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    core: crate::State,
    speech: SpeechState,
    mouse: mouse::State,
    keyboard: crate::keyboard::Keyboard,
    /// A tool word opened a tool over a passthrough context, so the tool keeps the pad until it closes or focus moves.
    tool_pad: ToolPad,
    text_field: bool,
    terminal_field: bool,
    opening_button: Option<ButtonName>,
    passthrough_buttons: Vec<ButtonName>,
    passthrough_ptt: bool,
    focus_gap: FocusGap,
    /// Buttons held when a focus gap gave the pad back; their releases reach nothing.
    gap_held: Vec<ButtonName>,
    takeback: Takeback,
    frames: Vec<Frame>,
    settings: Settings,
    launcher: Option<crate::launcher::Launcher>,
    choice_list: Option<crate::choice_list::List>,
    choice: Option<crate::choice::Open>,
    /// The right stick's last vertical sample; ticks scroll an open choice list with it.
    choice_stick: i16,
    choice_buttons: Vec<ButtonName>,
    capture: CaptureChoice,
    help_overlay: Option<crate::help_overlay::HelpOverlay>,
    help_buttons: Vec<ButtonName>,
    overlay_stack: Vec<Overlay>,
    secret_prompt: SecretPrompt,
    adjuster: Option<crate::adjuster::Gauge>,
    pending_read: crate::adjuster::PendingRead,
    adjusters: Vec<(usize, tehuti_protocol::Adjuster)>,
    adjuster_buttons: Vec<ButtonName>,
    /// The left stick's last vertical sample, so a gauge opens already moving.
    adjuster_stick: i16,
    update: crate::update::UpdateState,
    /// Focused index among active mode chips on the bar, at columns level.
    bar_chip_focus: Option<usize>,
    /// Buttons consumed while focusing a bar chip, held through release.
    bar_buttons: Vec<ButtonName>,
    quick_info: crate::quick_info::QuickInfo,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CaptureChoice {
    recording: bool,
    commands: Vec<crate::menu::Command>,
    stick_engaged: bool,
    stick_sample: (i16, i16),
}

impl State {
    #[must_use]
    pub fn new(core: crate::State) -> Self {
        Self {
            core,
            speech: SpeechState::default(),
            mouse: mouse::State::default(),
            keyboard: crate::keyboard::Keyboard::default(),
            tool_pad: ToolPad::default(),
            text_field: false,
            terminal_field: false,
            opening_button: None,
            passthrough_buttons: Vec::new(),
            passthrough_ptt: false,
            focus_gap: FocusGap::Idle,
            gap_held: Vec::new(),
            takeback: Takeback::Idle,
            frames: Vec::new(),
            settings: Settings::default(),
            launcher: None,
            choice_list: None,
            choice: None,
            choice_stick: 0,
            choice_buttons: Vec::new(),
            capture: CaptureChoice::default(),
            help_overlay: None,
            help_buttons: Vec::new(),
            overlay_stack: Vec::new(),
            secret_prompt: SecretPrompt::Hidden,
            adjuster: None,
            pending_read: crate::adjuster::PendingRead::Idle,
            adjusters: Vec::new(),
            adjuster_buttons: Vec::new(),
            adjuster_stick: 0,
            update: crate::update::UpdateState::default(),
            bar_chip_focus: None,
            bar_buttons: Vec::new(),
            quick_info: crate::quick_info::QuickInfo::default(),
        }
    }

    pub const fn set_recording(&mut self, recording: bool) {
        self.capture.recording = recording;
    }

    /// The quick info item currently displayed, if any.
    #[must_use]
    pub const fn quick_info(&self) -> Option<crate::quick_info::InfoItem> {
        self.quick_info.shown()
    }

    #[must_use]
    pub fn overlay_owns_pad(&self) -> bool {
        let tool_open = self.keyboard.is_open() || self.mouse.active();
        self.help_overlay.is_some()
            || self.update.confirmation().is_some()
            || self.update.chip_focused()
            || self.adjuster.is_some()
            || self.pending_read.is_pending()
            || (!self.capture.commands.is_empty() && self.choice_list_open())
            || (self.tool_pad == ToolPad::Held && tool_open)
    }

    #[must_use]
    pub const fn help_overlay(&self) -> Option<&crate::help_overlay::HelpOverlay> {
        self.help_overlay.as_ref()
    }

    const fn help_overlay_open(&self) -> bool {
        self.help_overlay.is_some()
    }

    /// Release badge, bar chip focus and update confirmation state.
    #[must_use]
    pub const fn update(&self) -> &crate::update::UpdateState {
        &self.update
    }

    /// Overlay prompt for a pending update or rollback confirmation, when open.
    #[must_use]
    pub fn update_confirmation_text(&self) -> Option<String> {
        self.update.confirmation_text(self.core.pad_family())
    }

    fn sync_bar_update(&mut self) {
        self.core
            .set_bar_update(self.update.available().is_some(), self.update.chip_focused());
    }

    #[must_use]
    pub const fn adjuster(&self) -> Option<&crate::adjuster::Gauge> {
        self.adjuster.as_ref()
    }

    #[must_use]
    pub const fn core(&self) -> &crate::State {
        &self.core
    }

    pub const fn core_mut(&mut self) -> &mut crate::State {
        &mut self.core
    }

    /// Whether a transcript maps to nothing; see [`crate::speech_falls_through`].
    #[must_use]
    pub fn speech_falls_through(&self, phrase: &str) -> bool {
        crate::speech_falls_through(&self.core, phrase)
    }

    /// The phrases a model may choose from for a transcript that matches nothing; see
    /// [`crate::unmatched_speech_commands`].
    #[must_use]
    pub fn unmatched_speech_commands(&self, phrase: &str) -> Option<Vec<String>> {
        crate::unmatched_speech_commands(&self.core, phrase)
    }

    /// The on-screen keyboard, for drawing it.
    #[must_use]
    pub const fn keyboard(&self) -> &crate::keyboard::Keyboard {
        &self.keyboard
    }

    /// Ends text entry when the desktop session exits.
    pub fn close_keyboard(&mut self) {
        self.keyboard.close();
    }

    /// Drains completed keyboard sessions.
    pub fn take_keyboard_summaries(&mut self) -> Vec<crate::keyboard::SessionSummary> {
        self.keyboard.take_summaries()
    }

    /// Drains the keyboard's explicit live replacements.
    pub fn take_keyboard_edits(&mut self) -> Vec<crate::keyboard::Edit> {
        self.keyboard.take_edits()
    }

    /// Records delivery of the keyboard's live edit.
    pub const fn keyboard_edit_applied(&mut self) {
        self.keyboard.edit_applied();
    }

    /// Applies the application's committed surrounding text to the keyboard.
    pub fn set_keyboard_surrounding(&mut self, surrounding: Option<(String, usize, usize)>) {
        self.keyboard.set_surrounding(surrounding);
    }

    #[must_use]
    pub const fn settings(&self) -> &Settings {
        &self.settings
    }

    #[must_use]
    pub const fn toggles(&self) -> &crate::toggles::Toggles {
        &self.settings.toggles
    }

    #[must_use]
    pub const fn bar_chip_focus(&self) -> Option<usize> {
        self.bar_chip_focus
    }

    #[must_use]
    pub const fn secret_prompt_visible(&self) -> bool {
        matches!(self.secret_prompt, SecretPrompt::Visible)
    }

    /// The open launcher, if the open list is one.
    #[must_use]
    pub fn launcher(&self) -> Option<&crate::launcher::Launcher> {
        self.launcher
            .as_ref()
            .filter(|launcher| launcher.list().is_open())
    }

    #[must_use]
    pub fn choice_list(&self) -> Option<&crate::choice_list::List> {
        self.launcher
            .as_ref()
            .map(crate::launcher::Launcher::list)
            .filter(|list| list.is_open())
            .or(self.choice_list.as_ref())
    }

    /// The shared choice overlay, open or answered.
    #[must_use]
    pub const fn choice(&self) -> Option<&crate::choice::Open> {
        self.choice.as_ref()
    }

    fn choice_open(&self) -> bool {
        self.choice.as_ref().is_some_and(crate::choice::Open::is_open)
    }

    /// True while either the choice list or the shared choice owns the pad.
    fn choice_list_open(&self) -> bool {
        self.choice_open() || self.choice_list().is_some_and(crate::choice_list::List::is_open)
    }

    /// Frames still waiting for replies or resumption.
    #[must_use]
    pub const fn busy(&self) -> usize {
        self.frames.len()
    }
}

const fn tick_tasks(elapsed: Duration) -> [Task; 4] {
    [
        Task::Route(Event::Tick { elapsed }),
        Task::Supervise,
        Task::PollSpeech(elapsed),
        Task::PollSources,
    ]
}

fn event_tasks(event: Event, elapsed: Duration) -> Vec<Task> {
    if let Event::Tick { elapsed: tick } = event {
        return tick_tasks(tick).into();
    }
    if let Event::Focus { .. } = event {
        let mut tasks = vec![
            Task::Supervise,
            Task::ResetSecretFocus,
            Task::Speech(SpeechInput::Cancel),
            Task::Route(event),
        ];
        tasks.push(Task::ReadClock);
        return tasks;
    }
    let mut tasks: Vec<Task> = tick_tasks(elapsed).into();
    tasks.push(Task::Supervise);
    tasks.push(Task::Controller(event));
    tasks
}

/// Whether a tool word's tool holds the pad over a passthrough context.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ToolPad {
    #[default]
    Idle,
    Held,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum SecretPrompt {
    #[default]
    Hidden,
    Visible,
}

impl From<bool> for SecretPrompt {
    fn from(visible: bool) -> Self {
        if visible { Self::Visible } else { Self::Hidden }
    }
}

/// How long focus may rest on no window before a passthrough window gives up the pad.
/// Helper surfaces flicker focus away several times a second, each gap far shorter.
pub const FOCUS_GAP_GRACE: Duration = Duration::from_millis(500);

/// Focus on no window while a passthrough window keeps the pad.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum FocusGap {
    #[default]
    Idle,
    /// Focus left for no window this long ago; the pad stays passed through.
    Away(Duration),
    /// The next focus on no window applies at once.
    Leaving,
}

enum GapStep {
    Route(Box<Input>, Vec<Effect>),
    Done(Vec<Effect>),
}

const fn no_window() -> Event {
    Event::Focus {
        app_id: None,
        title: String::new(),
    }
}

fn pad_passed_through(state: &State) -> bool {
    state.core.passthrough() && !state.overlay_owns_pad()
}

const fn input_elapsed(input: &Input) -> Duration {
    if let Input::Tick { elapsed }
    | Input::Event {
        event: Event::Tick { elapsed },
        ..
    }
    | Input::ClockRead(elapsed) = input
    {
        return *elapsed;
    }
    if let Input::Event { elapsed, .. } = input {
        return *elapsed;
    }
    Duration::ZERO
}

fn leave_gap(state: &mut State) -> Vec<Effect> {
    state.focus_gap = FocusGap::Leaving;
    vec![Effect::Handle(no_window())]
}

/// Holds a passthrough window's pad through a short focus gap to no window.
fn focus_gap(state: &mut State, input: Input) -> GapStep {
    if input == Input::FocusedWindowClosed {
        state.keyboard.close();
        if matches!(state.focus_gap, FocusGap::Away(_)) {
            return GapStep::Done(leave_gap(state));
        }
        if pad_passed_through(state) {
            state.focus_gap = FocusGap::Leaving;
        }
        return GapStep::Done(Vec::new());
    }
    if let Input::Event {
        event: Event::Focus { app_id, title },
        ..
    } = &input
    {
        let gap = core::mem::take(&mut state.focus_gap);
        if matches!(gap, FocusGap::Away(_)) && state.core.has_focus(app_id.as_deref(), title) {
            return GapStep::Done(Vec::new());
        }
        if app_id.is_none() {
            if gap == FocusGap::Leaving {
                state.gap_held.clone_from(&state.passthrough_buttons);
                state.core.set_context_ancestors(None, Vec::new());
            } else if matches!(gap, FocusGap::Away(_)) {
                state.focus_gap = gap;
                return GapStep::Done(Vec::new());
            } else if pad_passed_through(state) {
                state.focus_gap = FocusGap::Away(Duration::ZERO);
                return GapStep::Done(Vec::new());
            }
        }
        return GapStep::Route(Box::new(input), Vec::new());
    }
    let mut effects = Vec::new();
    if let FocusGap::Away(away) = state.focus_gap {
        let away = away.saturating_add(input_elapsed(&input));
        state.focus_gap = FocusGap::Away(away);
        if away >= FOCUS_GAP_GRACE {
            effects = leave_gap(state);
            effects.push(Effect::FocusGapExpired);
        }
    }
    if let Input::Event {
        event: Event::Button { name, state: button },
        elapsed,
    } = &input
        && let Some(index) = state.gap_held.iter().position(|held| held == name)
    {
        let _released = state.gap_held.remove(index);
        if *button == ButtonState::Released {
            return GapStep::Route(Box::new(Input::Tick { elapsed: *elapsed }), effects);
        }
    }
    GapStep::Route(Box::new(input), effects)
}

/// Advances routing by one input. Performs no I/O.
#[must_use]
pub fn step(mut state: State, input: Input) -> (State, Vec<Effect>) {
    if matches!(
        &input,
        Input::Event {
            event: Event::Button { .. },
            ..
        } | Input::Sticks(_)
    ) {
        state.keyboard.record_input();
    }
    let (input, mut gap) = match focus_gap(&mut state, input) {
        GapStep::Done(effects) => return (state, effects),
        GapStep::Route(input, effects) => (*input, effects),
    };
    let (mut state, mut effects) = routed_step(state, input);
    if matches!(state.focus_gap, FocusGap::Away(_)) && !pad_passed_through(&state) {
        gap.append(&mut leave_gap(&mut state));
    }
    effects.append(&mut gap);
    (state, effects)
}

/// Routes one input as if focus always applied at once.
fn routed_step(mut state: State, input: Input) -> (State, Vec<Effect>) {
    let mut released = Vec::new();
    if matches!(
        &input,
        Input::Event {
            event: Event::Focus { .. },
            ..
        } | Input::ControllerDisconnected
    ) {
        state.core.pad_taken_back = false;
        state.takeback = Takeback::Idle;
        state.passthrough_buttons.clear();
        state.passthrough_ptt = false;
        release_held_keys(&mut state, &mut released);
    }
    if matches!(
        &input,
        Input::Event {
            event: Event::Focus { .. },
            ..
        } | Input::ControllerDisconnected
    ) {
        if state.pending_read.is_pending() {
            state.pending_read = crate::adjuster::PendingRead::Idle;
        }
        if let Some(mut gauge) = state.adjuster.take() {
            gauge.revert();
            released.push(adjuster_effect(&gauge, true));
        }
        state.help_overlay = None;
        state.bar_chip_focus = None;
        state.bar_buttons.clear();
    }
    let depth = state.frames.len();
    let is_reply = matches!(
        input,
        Input::ClockRead(_)
            | Input::PluginActive(_)
            | Input::PluginRequest(_)
            | Input::Supervised(_)
            | Input::SecretConfirmation(_)
            | Input::SpeechSent(_)
            | Input::SpeechPolled(_)
            | Input::Resume
    );
    let (mut state, mut routed) = step_input(state, input);
    let mut effects = released;
    effects.append(&mut routed);
    sync_bar_toggles(&mut state);
    release_on_open(&mut state, &mut effects);
    release_passthrough_overlays(&mut state, &mut effects);
    sync_bar_toggles(&mut state);
    state.overlay_stack = open_overlays(&state);
    if (is_reply && state.frames.len() == depth) || state.frames.len() > depth {
        run(state, effects)
    } else {
        (state, effects)
    }
}

/// Applies the focused context’s draft retention and terminal layout.
fn sync_keyboard_config(state: &mut State) {
    state.keyboard.set_pad_family(state.core.pad_family());
    state.settings.pad_family = state.core.pad_family();
    state.mouse.pad_family = state.core.pad_family();
    state.keyboard.set_keep_draft(state.core.keep_keyboard_draft());
    state.keyboard.set_word_repeat(state.core.keyboard_word_repeat());
    state.keyboard.set_repeat(state.core.keyboard_repeat());
    let terminal = state.terminal_field || state.core.terminal_config().0;
    if terminal != state.keyboard.terminal() {
        state.keyboard.set_terminal(terminal);
    }
}

/// Opens the volume gauge once the pending read arrives.
fn volume_read(mut state: State, value: Option<u8>) -> State {
    if state.pending_read == crate::adjuster::PendingRead::Volume {
        state.pending_read = crate::adjuster::PendingRead::Idle;
        state.adjuster = value.map(crate::adjuster::Gauge::volume);
        adjustment::seed_stick(&mut state);
    }
    state
}

/// Opens the brightness gauge once the pending read arrives.
fn brightness_read(mut state: State, value: Option<u8>) -> State {
    if state.pending_read == crate::adjuster::PendingRead::Brightness {
        state.pending_read = crate::adjuster::PendingRead::Idle;
        state.adjuster = value.map(crate::adjuster::Gauge::brightness);
        adjustment::seed_stick(&mut state);
    }
    if value.is_none() {
        state.core.clear_bar_feedback();
        if state
            .adjuster
            .as_ref()
            .is_some_and(crate::adjuster::Gauge::is_brightness)
        {
            state.adjuster = None;
        }
    }
    state
}

/// Opens a size stepper once the pending read arrives.
fn size_read(mut state: State, value: Option<u32>) -> State {
    if let crate::adjuster::PendingRead::Size(axis) = state.pending_read {
        state.pending_read = crate::adjuster::PendingRead::Idle;
        state.adjuster = value.map(|current| crate::adjuster::Gauge::size(axis, current));
    }
    state
}

#[expect(
    clippy::too_many_lines,
    reason = "one exhaustive match over every input, each arm handing off"
)]
fn step_input(mut state: State, input: Input) -> (State, Vec<Effect>) {
    match input {
        Input::Menu(command) => {
            let mut effects = Vec::new();
            release_pad(&mut state, Handoff::Open(Overlay::SystemMenu), &mut effects);
            state.core.menu = Some(state.core.new_menu().selecting(command));
            (state, effects)
        }
        Input::Launcher(launcher) => open_launcher(state, *launcher),
        Input::CloseInvitation => {
            state.launcher = state.launcher.filter(|launcher| !launcher.is_invitation());
            (state, Vec::new())
        }
        Input::Adjusters(registrations) => {
            state.adjusters = registrations;
            (state, Vec::new())
        }
        Input::PluginToggles(registrations) => {
            state.settings.sync_plugin_toggles(registrations);
            (state, Vec::new())
        }
        Input::Volume(value) => (volume_read(state, value), Vec::new()),
        Input::AudioMuted(muted) => {
            apply_mute(&mut state, muted);
            (state, Vec::new())
        }
        Input::MicrophoneMuted(muted) => {
            apply_microphone_mute(&mut state, muted);
            (state, Vec::new())
        }
        Input::AudioOutputSelected(result) => {
            apply_output_selected(&mut state, result);
            (state, Vec::new())
        }
        Input::Brightness(value) => (brightness_read(state, value), Vec::new()),
        Input::WindowSize(value) => (size_read(state, value), Vec::new()),
        Input::ChoiceList(slots) => {
            state.launcher = None;
            state.capture.commands.clear();
            state.capture.stick_engaged = stick_engaged(state.capture.stick_sample);
            state.choice_list = Some(crate::choice_list::List::new(slots));
            (state, Vec::new())
        }
        Input::ReleaseInfo(info) => {
            state.settings.configure_previous_version(info.previous.clone());
            state.update.set_info(info);
            state.sync_bar_update();
            (state, Vec::new())
        }
        Input::OfferRollback => {
            state.update.offer_failed_start_rollback();
            state.sync_bar_update();
            (state, Vec::new())
        }
        Input::UpdateFinished(outcome) => {
            state.update.finish(outcome);
            state
                .settings
                .configure_previous_version(state.update.previous().map(str::to_owned));
            state.sync_bar_update();
            (state, Vec::new())
        }
        Input::Choice(choice) => open_choice(state, *choice),
        input @ (Input::DisplayModes { .. }
        | Input::BarFont(_)
        | Input::ModalityLog(_)
        | Input::DisplayScale(_)
        | Input::Wallpapers { .. }
        | Input::WallpaperSaved(_)
        | Input::ModeApplied(_)
        | Input::ControllerBindings(_)
        | Input::ControllerDeadzones(_)
        | Input::ControllerRecentres(_)
        | Input::ActiveController(_)
        | Input::Controllers(_)
        | Input::Microphones(_)
        | Input::RemoteHosts(_)
        | Input::InputChoices { .. }) => settings_input(state, input),
        input @ (Input::Tick { .. }
        | Input::Event { .. }
        | Input::FocusTitle { .. }
        | Input::Speech(_)
        | Input::PluginExited { .. }) => frame_input(state, input),
        input @ (Input::SecretPrompt(_)
        | Input::Sticks(_)
        | Input::TextField { .. }
        | Input::ControllerDisconnected
        | Input::FocusedWindowClosed) => state_input(state, &input),
        Input::PluginReply { key, result } => plugin_reply(state, key, result),
        Input::PluginHandled { key } => plugin_handled(state, key),
        reply @ (Input::ClockRead(_)
        | Input::PluginActive(_)
        | Input::PluginRequest(_)
        | Input::Supervised(_)
        | Input::SecretConfirmation(_)
        | Input::SpeechSent(_)
        | Input::SpeechPolled(_)
        | Input::Resume) => {
            let mut effects = Vec::new();
            resume(&mut state, reply, &mut effects);
            run(state, effects)
        }
    }
}

fn open_launcher(mut state: State, launcher: crate::launcher::Launcher) -> (State, Vec<Effect>) {
    state.choice_list = None;
    state.capture.commands.clear();
    state.capture.stick_engaged = stick_engaged(state.capture.stick_sample);
    state.launcher = Some(launcher);
    let mut effects = Vec::new();
    release_pad(&mut state, Handoff::Open(Overlay::ChoiceList), &mut effects);
    (state, effects)
}

fn open_choice(mut state: State, choice: crate::choice::Choice) -> (State, Vec<Effect>) {
    state.choice = Some(crate::choice::Open::new(choice));
    let mut effects = Vec::new();
    release_pad(&mut state, Handoff::Open(Overlay::ChoiceList), &mut effects);
    (state, effects)
}

fn frame_input(state: State, input: Input) -> (State, Vec<Effect>) {
    let tasks = match input {
        Input::Tick { elapsed } => tick_tasks(elapsed).into(),
        Input::Event { event, elapsed } => event_tasks(event, elapsed),
        Input::FocusTitle { app_id, title } => vec![
            Task::Supervise,
            Task::Route(Event::Focus { app_id, title }),
            Task::ReadClock,
        ],
        Input::Speech(input) => vec![Task::Speech(input)],
        Input::PluginExited { plugin } => vec![Task::PluginExited(plugin)],
        Input::Menu(_)
        | Input::Launcher(_)
        | Input::CloseInvitation
        | Input::Adjusters(_)
        | Input::PluginToggles(_)
        | Input::Volume(_)
        | Input::AudioMuted(_)
        | Input::MicrophoneMuted(_)
        | Input::AudioOutputSelected(_)
        | Input::Brightness(_)
        | Input::WindowSize(_)
        | Input::ChoiceList(_)
        | Input::Choice(_)
        | Input::DisplayModes { .. }
        | Input::Wallpapers { .. }
        | Input::WallpaperSaved(_)
        | Input::BarFont(_)
        | Input::ModalityLog(_)
        | Input::DisplayScale(_)
        | Input::ModeApplied(_)
        | Input::ControllerBindings(_)
        | Input::ControllerDeadzones(_)
        | Input::ControllerRecentres(_)
        | Input::ActiveController(_)
        | Input::Controllers(_)
        | Input::Microphones(_)
        | Input::RemoteHosts(_)
        | Input::InputChoices { .. }
        | Input::SecretPrompt(_)
        | Input::Sticks(_)
        | Input::TextField { .. }
        | Input::ControllerDisconnected
        | Input::FocusedWindowClosed
        | Input::PluginReply { .. }
        | Input::PluginHandled { .. }
        | Input::ClockRead(_)
        | Input::PluginActive(_)
        | Input::PluginRequest(_)
        | Input::Supervised(_)
        | Input::SecretConfirmation(_)
        | Input::SpeechSent(_)
        | Input::SpeechPolled(_)
        | Input::ReleaseInfo(_)
        | Input::OfferRollback
        | Input::UpdateFinished(_)
        | Input::Resume => Vec::new(),
    };
    run_tasks(state, tasks, Vec::new())
}

#[expect(
    clippy::too_many_lines,
    reason = "one exhaustive match over every input, updating state only"
)]
fn state_input(mut state: State, input: &Input) -> (State, Vec<Effect>) {
    let mut effects = Vec::new();
    match input {
        Input::SecretPrompt(visible) => state.secret_prompt = SecretPrompt::from(*visible),
        Input::Sticks(sticks) => {
            state.choice_stick = sticks.right.1;
            adjuster_sticks(&mut state, *sticks);
        }
        Input::TextField {
            active,
            changed,
            kind,
        } => {
            if apply_text_field(&mut state, *active, *changed, *kind) {
                return run_tasks(state, vec![Task::Speech(SpeechInput::Cancel)], effects);
            }
        }
        Input::ControllerDisconnected => disconnect_controller(&mut state, &mut effects),
        Input::FocusedWindowClosed
        | Input::Menu(_)
        | Input::Launcher(_)
        | Input::CloseInvitation
        | Input::Adjusters(_)
        | Input::PluginToggles(_)
        | Input::Volume(_)
        | Input::AudioMuted(_)
        | Input::MicrophoneMuted(_)
        | Input::AudioOutputSelected(_)
        | Input::Brightness(_)
        | Input::WindowSize(_)
        | Input::ChoiceList(_)
        | Input::Choice(_)
        | Input::DisplayModes { .. }
        | Input::Wallpapers { .. }
        | Input::WallpaperSaved(_)
        | Input::BarFont(_)
        | Input::ModalityLog(_)
        | Input::DisplayScale(_)
        | Input::ModeApplied(_)
        | Input::ControllerBindings(_)
        | Input::ControllerDeadzones(_)
        | Input::ControllerRecentres(_)
        | Input::ActiveController(_)
        | Input::Controllers(_)
        | Input::Microphones(_)
        | Input::RemoteHosts(_)
        | Input::InputChoices { .. }
        | Input::Tick { .. }
        | Input::Event { .. }
        | Input::FocusTitle { .. }
        | Input::Speech(_)
        | Input::PluginExited { .. }
        | Input::PluginReply { .. }
        | Input::PluginHandled { .. }
        | Input::ClockRead(_)
        | Input::PluginActive(_)
        | Input::PluginRequest(_)
        | Input::Supervised(_)
        | Input::SecretConfirmation(_)
        | Input::SpeechSent(_)
        | Input::SpeechPolled(_)
        | Input::ReleaseInfo(_)
        | Input::OfferRollback
        | Input::UpdateFinished(_)
        | Input::Resume => {}
    }
    (state, effects)
}

fn run_tasks(mut state: State, tasks: Vec<Task>, effects: Vec<Effect>) -> (State, Vec<Effect>) {
    state.frames.push(Frame {
        tasks: tasks.into(),
        awaiting: None,
    });
    run(state, effects)
}

/// Inputs that only update the settings view.
#[expect(
    clippy::too_many_lines,
    reason = "one exhaustive match over every input, handling settings variants"
)]
fn settings_input(mut state: State, input: Input) -> (State, Vec<Effect>) {
    let mut effects = Vec::new();
    match input {
        Input::DisplayModes { modes, current } => state.settings.configure(modes, current),
        Input::BarFont(font) => state.settings.bar_font = font,
        Input::ModalityLog(enabled) => state.settings.modality_log = enabled,
        Input::DisplayScale(scale) => state.settings.scale = scale,
        Input::Wallpapers {
            names,
            locked,
            current,
        } => state.settings.configure_wallpapers(names, locked, current),
        Input::WallpaperSaved(index) => state.settings.wallpaper_saved(index),
        Input::ModeApplied(current) => state.settings.applied(current, &mut effects),
        Input::ControllerBindings(bindings) => state.settings.input.restore_bindings(&bindings),
        Input::ControllerDeadzones(deadzones) => state.settings.input.controller_deadzones = deadzones,
        Input::ControllerRecentres(rests) => state.settings.input.controller_recentres = rests,
        Input::ActiveController(name) => {
            let binding = state.settings.input.pad_settings(&name).push_to_talk;
            state.core.set_controller_push_to_talk(binding);
            state.settings.input.active_controller = Some(name);
        }
        Input::Controllers(names) => state.settings.configure_controllers(names),
        Input::Microphones(microphones) => state.settings.configure_microphones(microphones),
        Input::RemoteHosts(hosts) => state.settings.configure_remote_hosts(hosts),
        Input::InputChoices {
            controller,
            microphone,
            disabled_controllers: off_pads,
            disabled_microphones,
        } => state
            .settings
            .restore_input(controller, microphone, &off_pads, disabled_microphones),
        Input::Menu(_)
        | Input::Launcher(_)
        | Input::CloseInvitation
        | Input::Adjusters(_)
        | Input::PluginToggles(_)
        | Input::Volume(_)
        | Input::AudioMuted(_)
        | Input::MicrophoneMuted(_)
        | Input::AudioOutputSelected(_)
        | Input::Brightness(_)
        | Input::WindowSize(_)
        | Input::ChoiceList(_)
        | Input::Choice(_)
        | Input::Tick { .. }
        | Input::Event { .. }
        | Input::ClockRead(_)
        | Input::Speech(_)
        | Input::PluginReply { .. }
        | Input::PluginHandled { .. }
        | Input::PluginExited { .. }
        | Input::TextField { .. }
        | Input::ControllerDisconnected
        | Input::FocusedWindowClosed
        | Input::SecretPrompt(_)
        | Input::Sticks(_)
        | Input::PluginActive(_)
        | Input::PluginRequest(_)
        | Input::Supervised(_)
        | Input::SecretConfirmation(_)
        | Input::SpeechSent(_)
        | Input::SpeechPolled(_)
        | Input::ReleaseInfo(_)
        | Input::OfferRollback
        | Input::UpdateFinished(_)
        | Input::FocusTitle { .. }
        | Input::Resume => {}
    }
    (state, effects)
}

fn plugin_reply(
    mut state: State,
    key: RequestKey,
    result: Result<Vec<Action>, String>,
) -> (State, Vec<Effect>) {
    let (next, actions, rejection) =
        crate::plugin::step(state.core, crate::plugin::Input::Reply { key, result });
    state.core = next;
    let mut effects: Vec<_> = actions.into_iter().map(Effect::PluginAction).collect();
    effects.extend(rejection.map(Effect::PluginRejected));
    (state, effects)
}

fn plugin_handled(mut state: State, key: RequestKey) -> (State, Vec<Effect>) {
    let (next, _actions, _rejection) = crate::plugin::step(state.core, crate::plugin::Input::Handled { key });
    state.core = next;
    (state, Vec::new())
}

fn disconnect_controller(state: &mut State, effects: &mut Vec<Effect>) {
    release_pad(state, Handoff::Disconnect, effects);
    state.opening_button = None;
    state.choice_buttons.clear();
    if !state.capture.commands.is_empty() {
        state.capture.commands.clear();
        state.choice_list = None;
    }
    state.capture.stick_engaged = false;
    state.capture.stick_sample = (0, 0);
    state.adjuster_stick = 0;
    state.help_buttons.clear();
    state.help_overlay = None;
    state.update.controller_disconnected();
    state.sync_bar_update();
    state.bar_buttons.clear();
    state.bar_chip_focus = None;
    state.quick_info.clear_buttons();
    state.core.controller_disconnected();
}

fn stick_engaged(left: (i16, i16)) -> bool {
    u32::from(left.0.unsigned_abs().max(left.1.unsigned_abs())) >= crate::stick_actions::RELEASE_DEFLECTION
}

fn update_sticks(state: &mut State, sticks: Sticks) {
    if state.choice_list_open() && !state.settings.open && state.core.menu().is_none() {
        step_choice_list_stick(state, sticks.left);
        return;
    }
    state.capture.stick_engaged = false;
    if !state.help_overlay_open() && !state.core.passthrough() && state.core.menu().is_none() {
        state.keyboard.left_stick(sticks.left.0, sticks.left.1);
        state.mouse.sticks = sticks;
    }
}

fn step_choice_list_stick(state: &mut State, left: (i16, i16)) {
    let deflection = u32::from(left.0.unsigned_abs().max(left.1.unsigned_abs()));
    if deflection < crate::stick_actions::RELEASE_DEFLECTION {
        state.capture.stick_engaged = false;
        return;
    }
    if state.capture.stick_engaged || deflection < crate::stick_actions::FIRE_DEFLECTION {
        return;
    }
    state.capture.stick_engaged = true;
    let forward = if left.1.unsigned_abs() >= left.0.unsigned_abs() {
        left.1 > 0
    } else {
        left.0 > 0
    };
    if let Some(launcher) = state
        .launcher
        .as_mut()
        .filter(|launcher| launcher.list().is_open())
    {
        launcher.move_selection(forward);
    } else if let Some(list) = state.choice_list.as_mut().filter(|list| list.is_open()) {
        list.move_selection(forward);
    }
}

fn apply_text_field(
    state: &mut State,
    active: bool,
    changed: bool,
    kind: crate::keyboard::FieldKind,
) -> bool {
    update_text_field(state, active, changed, kind);
    if !active {
        state.keyboard.set_surrounding(None);
    }
    state.keyboard.password_field_active()
}

fn update_text_field(state: &mut State, active: bool, changed: bool, kind: crate::keyboard::FieldKind) {
    state.keyboard.set_field_kind(
        if active {
            kind
        } else {
            crate::keyboard::FieldKind::Normal
        },
        changed,
    );
    state.text_field = active;
    state.terminal_field = active && kind == crate::keyboard::FieldKind::Terminal;
    sync_keyboard_config(state);
}

/// Lifts every key a held pad button keeps down.
fn release_held_keys(state: &mut State, effects: &mut Vec<Effect>) {
    effects.extend(state.core.release_held_keys().into_iter().map(Effect::Apply));
}

#[derive(Clone, Copy)]
enum Handoff {
    Open(Overlay),
    Disconnect,
    Passthrough,
    Takeback,
}

fn release_pad(state: &mut State, handoff: Handoff, effects: &mut Vec<Effect>) {
    let owner = match handoff {
        Handoff::Open(owner) => owner,
        Handoff::Disconnect | Handoff::Passthrough | Handoff::Takeback => Overlay::Settings,
    };
    for layer in owner.below() {
        release_layer(state, layer, handoff, effects);
    }
    finish_handoff(state, handoff, effects);
}

fn release_layer(state: &mut State, layer: Overlay, handoff: Handoff, effects: &mut Vec<Effect>) {
    match layer {
        Overlay::HelpOverlay => {
            if matches!(
                handoff,
                Handoff::Open(Overlay::Settings | Overlay::SystemMenu)
                    | Handoff::Disconnect
                    | Handoff::Passthrough
            ) {
                state.help_overlay = None;
            }
        }
        Overlay::Adjuster => {
            if state.pending_read.is_pending() {
                state.pending_read = crate::adjuster::PendingRead::Idle;
            }
            if let Some(mut gauge) = state.adjuster.take() {
                gauge.revert();
                effects.push(adjuster_effect(&gauge, true));
            }
        }
        Overlay::Keyboard => {
            if state.keyboard.talking()
                && let Some(frame) = state.frames.last_mut()
            {
                frame.tasks.push_front(Task::Speech(SpeechInput::Cancel));
            }
            state.keyboard.release_all();
            if matches!(handoff, Handoff::Open(Overlay::Settings) | Handoff::Passthrough) {
                state.keyboard.close();
            }
        }
        Overlay::Mouse => release_pointer(state, handoff, effects),
        Overlay::Application => release_held_keys(state, effects),
        Overlay::Bar => {
            state.bar_chip_focus = None;
            state.update.blur_chip();
            state.sync_bar_update();
        }
        Overlay::Cursor
        | Overlay::UpdateConfirmation
        | Overlay::Settings
        | Overlay::ChoiceList
        | Overlay::SystemMenu
        | Overlay::Secret
        | Overlay::SecretUnavailable
        | Overlay::Notice
        | Overlay::MouseNotice => {}
    }
}

fn release_pointer(state: &mut State, handoff: Handoff, effects: &mut Vec<Effect>) {
    match handoff {
        Handoff::Disconnect | Handoff::Passthrough => state.mouse.disconnect(effects),
        Handoff::Open(_) | Handoff::Takeback => state.mouse.release(effects),
    }
}

fn finish_handoff(state: &mut State, handoff: Handoff, effects: &mut Vec<Effect>) {
    match handoff {
        Handoff::Open(Overlay::Settings) => {
            state.core.menu = None;
            effects.push(Effect::ResetSecretFocus);
        }
        Handoff::Passthrough => {
            state.settings.close(effects);
            state.capture.commands.clear();
            if let Some(list) = &mut state.choice_list {
                list.cancel();
            }
            if let Some(choice) = &mut state.choice {
                choice.cancel();
            }
        }
        Handoff::Open(Overlay::SystemMenu) => {
            if let Some(frame) = state.frames.last_mut() {
                frame.tasks.push_front(Task::Speech(SpeechInput::Cancel));
            }
        }
        Handoff::Open(_) | Handoff::Disconnect | Handoff::Takeback => {}
    }
}

fn release_passthrough_overlays(state: &mut State, effects: &mut Vec<Effect>) {
    if state.core.passthrough() && !state.overlay_owns_pad() {
        release_pad(state, Handoff::Passthrough, effects);
    }
}

fn open_overlays(state: &State) -> Vec<Overlay> {
    STACK
        .into_iter()
        .filter(|layer| match layer {
            Overlay::HelpOverlay => state.help_overlay.is_some(),
            Overlay::UpdateConfirmation => state.update.confirmation().is_some(),
            Overlay::Adjuster => state.adjuster.is_some() || state.pending_read.is_pending(),
            Overlay::Settings => state.settings.open,
            Overlay::ChoiceList => state.choice_list_open(),
            Overlay::SystemMenu => state.core.menu().is_some(),
            Overlay::Secret => state.secret_prompt == SecretPrompt::Visible,
            Overlay::Bar => state.update.chip_focused() || state.bar_chip_focus.is_some(),
            Overlay::Keyboard => state.keyboard.is_open(),
            Overlay::Mouse => state.mouse.active(),
            Overlay::Cursor
            | Overlay::SecretUnavailable
            | Overlay::Notice
            | Overlay::MouseNotice
            | Overlay::Application => false,
        })
        .collect()
}

fn release_on_open(state: &mut State, effects: &mut Vec<Effect>) {
    for owner in open_overlays(state) {
        if !state.overlay_stack.contains(&owner) {
            release_pad(state, Handoff::Open(owner), effects);
        }
    }
    state.overlay_stack = open_overlays(state);
}

fn resume(state: &mut State, reply: Input, effects: &mut Vec<Effect>) {
    let Some(frame) = state.frames.last_mut() else {
        return;
    };
    let Some(awaiting) = frame.awaiting.take() else {
        return;
    };
    match (awaiting, reply) {
        (Await::PluginActive(event), Input::PluginActive(active)) => {
            // "new <words>" opens the creation launcher unless a plugin handles speech or a context maps it.
            if !active && let Some(request) = unmapped_new_request(&state.core, &event) {
                effects.push(Effect::OpenLauncher(request));
                return;
            }
            frame.awaiting = Some(plugin_decision(&mut state.core, event, active, effects));
        }
        (
            Await::PluginRequest {
                event,
                mut actions,
                route,
                press: Some(press),
            },
            Input::PluginRequest(request),
        ) => {
            replay_press(&mut state.core, press, request, &mut actions);
            effects.push(Effect::DispatchPlugin {
                event: event.clone(),
                route,
            });
            frame.awaiting = Some(Await::PluginRequest {
                event,
                actions,
                route,
                press: None,
            });
        }
        (
            Await::PluginRequest {
                event,
                actions,
                route,
                press: None,
            },
            Input::PluginRequest(request),
        ) => finish_route(state, event, actions, route, request, effects),
        pair @ ((Await::ClockRead, Input::ClockRead(_))
        | (Await::Supervised, Input::Supervised(_))
        | (Await::SpeechPolled, Input::SpeechPolled(_))
        | (Await::SecretConfirmation(_), Input::SecretConfirmation(_))
        | (Await::SpeechSent, Input::SpeechSent(_))) => queue_reply(frame, pair),
        (_, _) => {
            let _aborted = state.frames.pop();
            effects.push(Effect::InvalidReply);
        }
    }
}

/// Steps core for an event and asks the plugin to decide it.
fn plugin_decision(core: &mut crate::State, event: Event, active: bool, effects: &mut Vec<Effect>) -> Await {
    let (actions, route, press) = step_routed(core, &event, active);
    effects.push(Effect::DispatchPlugin {
        event: press.clone().unwrap_or_else(|| event.clone()),
        route,
    });
    Await::PluginRequest {
        event,
        actions,
        route,
        press,
    }
}

/// The creation request for a "new <words>" phrase no context maps.
fn unmapped_new_request(core: &crate::State, event: &Event) -> Option<crate::unit_verbs::LauncherRequest> {
    let Event::Speech { text } = event else {
        return None;
    };
    crate::unit_verbs::new_request(text.as_str()).filter(|_| !core.context_maps_speech(text.as_str()))
}

/// Steps core for an event; a routed stick-modifier tap also returns its held-back press.
fn step_routed(
    core_state: &mut crate::State,
    event: &Event,
    active: bool,
) -> (Vec<Action>, bool, Option<Event>) {
    let held = matches!(
        event,
        Event::Button { name, state: tehuti_protocol::ButtonState::Released } if core_state.sticks.holds(*name)
    );
    let (next, actions, route) = crate::step_with_plugin(core::mem::take(core_state), event, active);
    *core_state = next;
    let press = match event {
        Event::Button { name, .. } if held && route => Some(Event::Button {
            name: *name,
            state: tehuti_protocol::ButtonState::Pressed,
        }),
        Event::Button { .. } | Event::Focus { .. } | Event::Tick { .. } | Event::Speech { .. } => None,
    };
    (actions, route, press)
}

/// Hands a replayed press to the plugin's request, if it made one.
fn replay_press(
    core_state: &mut crate::State,
    press: Event,
    request: Option<(RequestKey, Vec<Permission>)>,
    actions: &mut Vec<Action>,
) {
    let Some((key, permissions)) = request else {
        return;
    };
    let (next, mut routed, _) = crate::plugin::step(
        core::mem::take(core_state),
        crate::plugin::Input::Request {
            key,
            event: press,
            permissions,
        },
    );
    *core_state = next;
    actions.append(&mut routed);
}

fn queue_reply(frame: &mut Frame, pair: (Await, Input)) {
    match pair {
        (Await::SecretConfirmation(event), Input::SecretConfirmation(consumed)) => {
            if !consumed {
                frame.tasks.push_front(Task::Route(event));
            }
        }
        (Await::SpeechSent, Input::SpeechSent(sent)) => {
            if !sent {
                frame.tasks.push_front(Task::Speech(SpeechInput::Unavailable));
            }
        }
        pair => queue_batch(frame, pair),
    }
}

fn queue_batch(frame: &mut Frame, pair: (Await, Input)) {
    match pair {
        (Await::ClockRead, Input::ClockRead(elapsed)) => {
            for task in tick_tasks(elapsed).into_iter().rev() {
                frame.tasks.push_front(task);
            }
        }
        (Await::Supervised, Input::Supervised(exited)) => {
            for plugin in exited.into_iter().rev() {
                frame.tasks.push_front(Task::PluginExited(plugin));
            }
        }
        (Await::SpeechPolled, Input::SpeechPolled(inputs)) => {
            for input in inputs.into_iter().rev() {
                frame.tasks.push_front(Task::Speech(input));
            }
        }
        (_, _) => {}
    }
}

/// Completes routing once the plugin layer has answered.
fn finish_route(
    state: &mut State,
    event: Event,
    mut actions: Vec<Action>,
    route: bool,
    request: Option<(RequestKey, Vec<Permission>)>,
    effects: &mut Vec<Effect>,
) {
    let core_state = &mut state.core;
    if route {
        let (next, mut routed) = match request {
            Some((key, permissions)) => {
                let (next, routed, _) = crate::plugin::step(
                    core::mem::take(core_state),
                    crate::plugin::Input::Request {
                        key,
                        event: event.clone(),
                        permissions,
                    },
                );
                (next, routed)
            }
            None => crate::step(core::mem::take(core_state), &event),
        };
        *core_state = next;
        actions.append(&mut routed);
    }
    if let Event::Speech { text } = event {
        let first = actions.first().cloned();
        let fuzzy = state
            .core
            .fuzzy_speech_match(text.as_str())
            .filter(|matched| actions == matched.actions);
        effects.push(Effect::SpeechRouted {
            text,
            first,
            plugin: route,
            fuzzy,
        });
    }
    emit_actions(&mut state.quick_info, actions, effects);
}

fn emit_actions(
    quick_info: &mut crate::quick_info::QuickInfo,
    actions: Vec<Action>,
    effects: &mut Vec<Effect>,
) {
    for action in actions {
        if action == Action::CycleInfo {
            let item = quick_info.cycle();
            effects.push(Effect::ShowInfo(item));
        } else {
            effects.push(Effect::Apply(action));
        }
    }
}

/// Runs the top frame until it emits effects, waits for a reply or empties.
fn run(mut state: State, mut effects: Vec<Effect>) -> (State, Vec<Effect>) {
    loop {
        sync_bar_toggles(&mut state);
        let Some(frame) = state.frames.last_mut() else {
            return (state, effects);
        };
        if frame.awaiting.is_some() {
            return (state, effects);
        }
        if !effects.is_empty() {
            if frame.tasks.is_empty() {
                let _done = state.frames.pop();
            }
            return (state, effects);
        }
        let Some(task) = frame.tasks.pop_front() else {
            let _done = state.frames.pop();
            return (state, effects);
        };
        perform(&mut state, task, &mut effects);
        sync_bar_toggles(&mut state);
        release_on_open(&mut state, &mut effects);
    }
}

fn perform(state: &mut State, task: Task, effects: &mut Vec<Effect>) {
    match task {
        task @ (Task::ReadClock | Task::Supervise | Task::ConfirmSecret(_, _) | Task::PollSpeech(_)) => {
            query_task(state, task, effects);
        }
        task @ (Task::Speech(_) | Task::SpeechEffect(_)) => speech_task(state, task, effects),
        Task::Controller(event) => controller(state, event, effects),
        Task::Route(event) => route_event(state, event, effects),
        Task::ConfirmPressed(pressed) => effects.push(Effect::ConfirmPressed(pressed)),
        Task::ResetSecretFocus => effects.push(Effect::ResetSecretFocus),
        Task::PollSources => effects.push(Effect::PollSources),
        Task::PluginExited(plugin) => {
            state.settings.remove_plugin_toggles(plugin);
            let (next, actions, _) = crate::plugin::step(
                core::mem::take(&mut state.core),
                crate::plugin::Input::Exited { plugin },
            );
            state.core = next;
            effects.extend(actions.into_iter().map(Effect::PluginAction));
        }
    }
}

fn query_task(state: &mut State, task: Task, effects: &mut Vec<Effect>) {
    let Some(frame) = state.frames.last_mut() else {
        return;
    };
    match task {
        Task::ReadClock => {
            effects.push(Effect::ReadClock);
            frame.awaiting = Some(Await::ClockRead);
        }
        Task::Supervise => {
            effects.push(Effect::Supervise);
            frame.awaiting = Some(Await::Supervised);
        }
        Task::ConfirmSecret(button, event) => {
            effects.push(Effect::ConfirmSecret(button));
            frame.awaiting = Some(Await::SecretConfirmation(event));
        }
        Task::PollSpeech(elapsed) => {
            effects.push(Effect::PollSpeech(elapsed));
            frame.awaiting = Some(Await::SpeechPolled);
        }
        Task::Controller(_)
        | Task::Route(_)
        | Task::ConfirmPressed(_)
        | Task::ResetSecretFocus
        | Task::PollSources
        | Task::PluginExited(_)
        | Task::Speech(_)
        | Task::SpeechEffect(_) => {}
    }
}

fn speech_task(state: &mut State, task: Task, effects: &mut Vec<Effect>) {
    match task {
        Task::Speech(input) => speech(state, input, effects),
        Task::SpeechEffect(effect) => speech_effect(state, effect, effects),
        Task::ReadClock
        | Task::Supervise
        | Task::ConfirmSecret(_, _)
        | Task::PollSpeech(_)
        | Task::Controller(_)
        | Task::Route(_)
        | Task::ConfirmPressed(_)
        | Task::ResetSecretFocus
        | Task::PollSources
        | Task::PluginExited(_) => {}
    }
}

fn speech_effect(state: &mut State, effect: SpeechEffect, effects: &mut Vec<Effect>) {
    match effect {
        SpeechEffect::Interim { .. } => {}
        SpeechEffect::Speech { text, .. } => effects.push(Effect::Handle(Event::Speech { text })),
        SpeechEffect::Failed { session, reason } => effects.push(Effect::SpeechFailed { session, reason }),
        SpeechEffect::Start { .. } | SpeechEffect::Stop { .. } => {
            if let Some(launcher) = &mut state.launcher {
                launcher.stop_timer();
            }
            effects.push(Effect::SpeechCommand(effect));
            if let Some(frame) = state.frames.last_mut() {
                frame.awaiting = Some(Await::SpeechSent);
            }
        }
    }
}

/// Ticks an open or pending adjuster; true when the tick stops there.
fn adjuster_tick(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let Event::Tick { elapsed } = event else {
        return false;
    };
    if state.adjuster.is_none() && !state.pending_read.is_pending() {
        return false;
    }
    if let Some(actions) = crate::escape_chord(&mut state.core, event) {
        effects.extend(actions.into_iter().map(Effect::Apply));
    }
    if state.core.menu().is_none()
        && let Some(gauge) = &mut state.adjuster
        && gauge.tick(*elapsed)
    {
        effects.push(adjuster_effect(gauge, false));
    }
    if state
        .adjuster
        .as_ref()
        .is_some_and(crate::adjuster::Gauge::expired)
    {
        if let Some(gauge) = &state.adjuster {
            effects.push(adjuster_effect(gauge, true));
        }
        remember_adjuster(state);
        state.adjuster = None;
    }
    true
}

fn capture_event(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let Event::Speech { text } = event else {
        return false;
    };
    let Some(command) = crate::menu::capture_phrase(text.as_str()) else {
        return false;
    };
    if !state.capture.commands.is_empty() {
        state.capture.commands.clear();
        state.choice_list = None;
    }
    effects.push(Effect::RunMenuCommand(command));
    true
}

fn capture_chord(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let Event::Button { name, state: button } = event else {
        return false;
    };
    if !state.capture.commands.is_empty() && !state.core.chord_button_held(*name) {
        return false;
    }
    if state.core.chord_owner(*name, (*button).into()) != Some(crate::ownership::Why::GuideCaptureChord) {
        return false;
    }
    if *button == ButtonState::Pressed && (state.core.menu().is_some() || state.settings.open) {
        return false;
    }
    let fresh = *button == ButtonState::Pressed && !state.core.chord_button_held(*name);
    let _actions = crate::escape_chord(&mut state.core, event);
    if fresh {
        open_capture_choice(state, effects);
    }
    true
}

fn open_capture_choice(state: &mut State, effects: &mut Vec<Effect>) {
    let options = crate::menu::capture_options(state.capture.recording);
    state.launcher = None;
    state.capture.commands = options.into_iter().map(|(command, _, _)| command).collect();
    state.choice_list = Some(crate::choice_list::List::ordered(
        crate::menu::capture_choice_slots(state.capture.recording),
    ));
    state.capture.stick_engaged = stick_engaged(state.capture.stick_sample);
    release_pad(state, Handoff::Open(Overlay::ChoiceList), effects);
}

#[expect(
    clippy::too_many_lines,
    reason = "one ordered list of routing layers reads best whole"
)]
fn route_event(state: &mut State, event: Event, effects: &mut Vec<Effect>) {
    if matches!(event, Event::Focus { .. }) {
        state.tool_pad = ToolPad::Idle;
        if matches!(event, Event::Focus { app_id: None, .. }) {
            state.keyboard.close();
        }
    }
    if let Event::Tick { elapsed } = &event
        && state.quick_info.tick(*elapsed)
    {
        effects.push(Effect::DismissInfo);
    }
    if let Event::Tick { elapsed } = &event
        && let Some(choice) = &mut state.choice
    {
        choice.right_stick(state.choice_stick, *elapsed);
        choice.tick(*elapsed);
    }
    if launcher_event(state, &event, effects) {
        return;
    }
    if let Event::Speech { text } = &event
        && let Some(request) = crate::unit_verbs::launcher_request(text.as_str())
    {
        effects.push(Effect::OpenLauncher(request));
        return;
    }
    if let Event::Tick { elapsed } = &event
        && let Takeback::Holding(held) = &mut state.takeback
    {
        *held = held.saturating_add(*elapsed);
        if *held >= Duration::from_millis(500) {
            state.takeback = Takeback::Fired;
            state.core.pad_taken_back = !state.core.pad_taken_back;
            release_pad(state, Handoff::Takeback, effects);
        }
    }
    if state.core.passthrough()
        && !state.overlay_owns_pad()
        && matches!(event, Event::Button { .. } | Event::Tick { .. })
    {
        let (next, actions) = crate::step(core::mem::take(&mut state.core), &event);
        state.core = next;
        effects.extend(actions.into_iter().map(Effect::Apply));
        return;
    }
    if adjuster_tick(state, &event, effects) {
        return;
    }
    route_tick(state, &event, effects);
    let Some(route_frame) = state.frames.last_mut() else {
        return;
    };
    if let Event::Tick { elapsed } = event
        && state.core.menu().is_none()
        && !state.settings.open
        && state.help_overlay.is_none()
        && state.choice_list.as_ref().is_none_or(|list| !list.is_open())
    {
        if state.keyboard.tick(elapsed) {
            route_frame.tasks.push_front(Task::Speech(SpeechInput::Press));
        }
        if stick_tick(
            &mut state.core,
            &mut state.mouse,
            &mut state.quick_info,
            state.keyboard.is_open(),
            elapsed,
            effects,
        ) {
            for button in [ButtonState::Released, ButtonState::Pressed] {
                route_frame.tasks.push_front(Task::Route(Event::Button {
                    name: ButtonName::Select,
                    state: button,
                }));
            }
        }
    }
    effects.push(Effect::QueryPlugin(event.clone()));
    route_frame.awaiting = Some(Await::PluginActive(event));
}

/// Fires the focused context's `[sticks]` actions and moves the pointer with the sticks they leave
/// to mouse mode; true on a single View tap.
fn stick_tick(
    core: &mut crate::State,
    mouse: &mut mouse::State,
    quick_info: &mut crate::quick_info::QuickInfo,
    keyboard_open: bool,
    elapsed: Duration,
    effects: &mut Vec<Effect>,
) -> bool {
    if !keyboard_open {
        let actions = core.stick_actions(elapsed, mouse.sticks.left, mouse.sticks.right);
        emit_actions(quick_info, actions, effects);
    }
    let mapped = [
        core.maps_stick(tehuti_protocol::Stick::Left),
        core.maps_stick(tehuti_protocol::Stick::Right),
    ];
    mouse.tick(elapsed, !keyboard_open, mapped, effects)
}

fn settings_event(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let start = effects.len();
    let handled = state.settings.event(event, effects);
    if effects
        .get(start..)
        .is_some_and(|added| added.contains(&Effect::ApplyRollback))
    {
        if !state.update.start_running() {
            effects.retain(|effect| !matches!(effect, Effect::ApplyRollback));
            effects.push(Effect::UpdateNotice("UPDATE ALREADY RUNNING".into()));
        }
        state.sync_bar_update();
    }
    handled
}

fn route_tick(state: &mut State, event: &Event, effects: &mut Vec<Effect>) {
    if let Event::Tick { elapsed } = event {
        state.settings.tick(*elapsed, effects);
    }
}

fn system_menu(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    if matches!(
        event,
        Event::Button {
            name: ButtonName::Guide,
            ..
        }
    ) {
        guide_input(state, event, effects);
        return true;
    }
    if state.core.menu().is_some() {
        if let Some(actions) = crate::escape_chord(&mut state.core, event) {
            effects.extend(actions.into_iter().map(Effect::Apply));
        }
        if let Some(command) = crate::menu_input(&mut state.core, event) {
            if command == crate::menu::Command::Settings {
                state.settings.open = true;
                state.settings.page = Page::Categories;
            } else if command == crate::menu::Command::WhatCanISay {
                open_help_overlay(state);
            } else {
                effects.push(Effect::RunMenuCommand(command));
            }
        }
        return true;
    }
    if (state.core.guide_held() && matches!(start_state(event), ButtonState::Pressed)
        || state.core.start_in_chord)
        && matches!(
            event,
            Event::Button {
                name: ButtonName::Start,
                ..
            }
        )
    {
        let _response = state.keyboard.button(ButtonName::Start, start_state(event), true);
        state.keyboard.cancel_send();
        if let Some(actions) = crate::escape_chord(&mut state.core, event) {
            effects.extend(actions.into_iter().map(Effect::Apply));
        }
        return true;
    }
    false
}

fn guide_input(state: &mut State, event: &Event, effects: &mut Vec<Effect>) {
    if matches!(
        event,
        Event::Button {
            state: ButtonState::Pressed,
            ..
        }
    ) {
        state.settings.close(effects);
        state.help_overlay = None;
        state.update.cancel();
        state.sync_bar_update();
        state.bar_chip_focus = None;
    }
    let _response = state.keyboard.button(ButtonName::Guide, start_state(event), true);
    if let Some(actions) = crate::escape_chord(&mut state.core, event) {
        effects.extend(actions.into_iter().map(Effect::Apply));
    }
}

fn reserved_input(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    if let Event::Button { name, state: button } = event
        && state.update.consume_held_release(*name, *button)
    {
        return true;
    }
    sync_keyboard_config(state);
    let dictation = state.keyboard.is_open() && matches!(event, Event::Speech { .. });
    if adjuster_phrase(state, event, dictation, effects)
        || help_overlay_phrase(state, event, dictation)
        || mode_toggle_phrase(state, event, dictation, effects)
        || sound_phrase(state, event, dictation, effects)
        || quick_info_phrase(state, event, dictation, effects)
        || settings_phrase(state, event, dictation, effects)
        || crate::menu_button_release(&mut state.core, event)
        || reserved_safety(state, event, dictation, effects)
    {
        return true;
    }
    STACK
        .into_iter()
        .any(|layer| overlay_input(state, layer, event, dictation, effects))
}

fn open_help_overlay(state: &mut State) {
    state.launcher = None;
    state.choice_list = None;
    let adjusters: Vec<String> = state
        .adjusters
        .iter()
        .map(|(_, spec)| spec.name().to_owned())
        .collect();
    state.help_overlay = Some(state.core.help_overlay(&adjusters));
}

fn help_overlay_phrase(state: &mut State, event: &Event, dictation: bool) -> bool {
    if dictation
        || state.keyboard.password_field_active()
        || state.settings.open
        || state.core.menu().is_some()
    {
        return false;
    }
    let Event::Speech { text } = event else {
        return false;
    };
    if crate::tool_words::tool_word(text.as_str()) != Some(crate::tool_words::ToolWord::WhatCanISay) {
        return false;
    }
    open_help_overlay(state);
    true
}

fn quick_info_phrase(state: &mut State, event: &Event, dictation: bool, effects: &mut Vec<Effect>) -> bool {
    let blocking_list = state.choice_list_open()
        && !state
            .launcher
            .as_ref()
            .is_some_and(crate::launcher::Launcher::is_invitation);
    if dictation
        || state.keyboard.password_field_active()
        || state.settings.open
        || blocking_list
        || state.core.menu().is_some()
    {
        return false;
    }
    let Event::Speech { text } = event else {
        return false;
    };
    if !crate::quick_info_default(&state.core, text.as_str()) {
        return false;
    }
    let Some(item) = crate::quick_info::from_phrase(text.as_str()) else {
        return false;
    };
    let shown = state.quick_info.show(item);
    state.core.keyboard_feedback(shown.voice_name());
    effects.push(Effect::ShowInfo(shown));
    true
}

fn quick_info_input(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    if !state.quick_info.is_open() {
        return false;
    }
    let Event::Button {
        name,
        state: ButtonState::Pressed,
    } = event
    else {
        return false;
    };
    if *name != state.core.pad_family().button(crate::pad::Role::Back) {
        return false;
    }
    state.quick_info.claim_button(*name);
    if state.quick_info.dismiss() {
        effects.push(Effect::DismissInfo);
    }
    true
}

fn sync_bar_toggles(state: &mut State) {
    let active = state.settings.toggles.active_items();
    if state.core.level() != crate::Level::Columns || active.is_empty() {
        state.bar_chip_focus = None;
    } else if let Some(index) = state.bar_chip_focus {
        state.bar_chip_focus = Some(index.min(active.len().saturating_sub(1)));
    }
    let chips: Vec<(String, bool)> = active
        .iter()
        .enumerate()
        .map(|(index, item)| (item.display_name(), state.bar_chip_focus == Some(index)))
        .collect();
    state.core.bar.set_mode_chips(chips);
}

fn mode_toggle_phrase(state: &mut State, event: &Event, dictation: bool, effects: &mut Vec<Effect>) -> bool {
    if dictation
        || state.keyboard.password_field_active()
        || state.choice_list_open()
        || state.core.menu().is_some()
        || state.adjuster.is_some()
    {
        return false;
    }
    let Event::Speech { text } = event else {
        return false;
    };
    let Some((name, active)) = state.settings.toggles.parse_voice_destination(text.as_str()) else {
        return false;
    };
    if let Some(outcome) = state.settings.toggles.set(&name, active)
        && outcome.changed
    {
        effects.push(Effect::ModeToggleChanged {
            owner: outcome.toggle.owner,
            name: outcome.toggle.name,
            active: outcome.toggle.active,
        });
    }
    true
}

fn enter_bar_chip_focus(state: &mut State, name: ButtonName, button: ButtonState) -> bool {
    if button == ButtonState::Pressed
        && name == ButtonName::DpadDown
        && state.core.level() == crate::Level::Columns
        && !state.keyboard.is_open()
        && !state.mouse.active()
        && !state.settings.toggles.active_items().is_empty()
    {
        state.bar_chip_focus = Some(0);
        if !state.bar_buttons.contains(&name) {
            state.bar_buttons.push(name);
        }
        return true;
    }
    false
}

fn bar_chip_input(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let Event::Button { name, state: button } = event else {
        return false;
    };
    if state.core.guide_held() || state.core.push_to_talk(*name) {
        return false;
    }
    let Some(index) = state.bar_chip_focus else {
        return enter_bar_chip_focus(state, *name, *button);
    };
    if *button == ButtonState::Released {
        state.bar_buttons.retain(|held| held != name);
        return true;
    }
    if !state.bar_buttons.contains(name) {
        state.bar_buttons.push(*name);
    }
    let active_count = state.settings.toggles.active_items().len();
    if active_count == 0 {
        state.bar_chip_focus = None;
        return true;
    }
    let current = index.min(active_count.saturating_sub(1));
    step_bar_chip_focus(state, *name, current, active_count, effects);
    true
}

fn step_bar_chip_focus(
    state: &mut State,
    name: ButtonName,
    current: usize,
    active_count: usize,
    effects: &mut Vec<Effect>,
) {
    let family = state.core.pad_family();
    if matches!(name, ButtonName::DpadLeft | ButtonName::LeftBumper) {
        state.bar_chip_focus = Some(current.saturating_sub(1));
    } else if matches!(name, ButtonName::DpadRight | ButtonName::RightBumper) {
        state.bar_chip_focus = Some(current.saturating_add(1).min(active_count.saturating_sub(1)));
    } else if name == family.button(crate::pad::Role::Confirm) {
        if let Some(updated) = state.settings.toggles.turn_off_active(current) {
            effects.push(Effect::ModeToggleChanged {
                owner: updated.owner,
                name: updated.name,
                active: false,
            });
        }
        let remaining = state.settings.toggles.active_items().len();
        state.bar_chip_focus = (remaining > 0).then(|| current.min(remaining.saturating_sub(1)));
    } else if name == family.button(crate::pad::Role::Back) || name == ButtonName::DpadUp {
        state.bar_chip_focus = None;
    }
}

fn settings_phrase(state: &mut State, event: &Event, dictation: bool, effects: &mut Vec<Effect>) -> bool {
    !state.choice_list_open()
        && !dictation
        && matches!(event, Event::Speech { .. })
        && settings_event(state, event, effects)
}

fn reserved_safety(state: &mut State, event: &Event, dictation: bool, effects: &mut Vec<Effect>) -> bool {
    if !dictation && emergency_button(state, event) {
        return system_menu(state, event, effects);
    }
    if !dictation && capture_chord(state, event, effects) {
        return true;
    }
    if !dictation && state.core.menu().is_none() && sound_chord(state, event, effects) {
        return true;
    }
    if (dictation || state.core.menu().is_none()) && password_suppresses(state, event) {
        effects.push(Effect::PasswordSpeechIgnored);
        return true;
    }
    false
}

const fn emergency_button(state: &State, event: &Event) -> bool {
    matches!(
        event,
        Event::Button {
            name: ButtonName::Guide,
            ..
        }
    ) || ((state.core.guide_held() && matches!(start_state(event), ButtonState::Pressed)
        || state.core.start_in_chord)
        && matches!(
            event,
            Event::Button {
                name: ButtonName::Start,
                ..
            }
        ))
}

fn overlay_input(
    state: &mut State,
    layer: Overlay,
    event: &Event,
    dictation: bool,
    effects: &mut Vec<Effect>,
) -> bool {
    match layer {
        Overlay::HelpOverlay => help_overlay_input(state, event, effects),
        Overlay::UpdateConfirmation => update_confirmation_input(state, event, effects),
        Overlay::ChoiceList => {
            if state.choice_open() {
                choice_input(state, event)
            } else if state
                .launcher
                .as_ref()
                .is_some_and(|launcher| launcher.list().is_open())
            {
                !matches!(event, Event::Tick { .. }) && launcher_event(state, event, effects)
            } else {
                choice_list_input(state, event, effects)
            }
        }
        Overlay::Adjuster => adjuster_input(state, event, effects),
        Overlay::Settings => settings_input_layer(state, event, dictation, effects),
        Overlay::SystemMenu => !dictation && system_menu(state, event, effects),
        Overlay::Secret => secret_input(state, event),
        Overlay::Bar => {
            (!dictation && bar_chip_input(state, event, effects)) || bar_update_input(state, event, dictation)
        }
        Overlay::Notice => quick_info_input(state, event, effects),
        Overlay::Keyboard => keyboard(state, event, effects),
        Overlay::Mouse => mouse_event(state, event, effects),
        Overlay::Application | Overlay::Cursor | Overlay::SecretUnavailable | Overlay::MouseNotice => false,
    }
}

fn update_phrase(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    use crate::update::{Phrase, RequestOutcome, parse_phrase};
    let Event::Speech { text } = event else {
        return false;
    };
    let Some(phrase) = parse_phrase(text.as_str()) else {
        return false;
    };
    if phrase == Phrase::Update && state.core.context_maps_speech(text.as_str()) {
        return false;
    }
    let outcome = match phrase {
        Phrase::Update => state.update.request_update(false),
        Phrase::PreviousVersion => state.update.request_rollback(false),
    };
    match (phrase, outcome) {
        (_, RequestOutcome::Prompted) => {}
        (Phrase::Update, RequestOutcome::Unavailable) => {
            effects.push(Effect::UpdateNotice("NO UPDATE AVAILABLE".into()));
        }
        (Phrase::PreviousVersion, RequestOutcome::Unavailable) => {
            effects.push(Effect::UpdateNotice("NO PREVIOUS VERSION AVAILABLE".into()));
        }
        (_, RequestOutcome::AlreadyRunning) => {
            effects.push(Effect::UpdateNotice("UPDATE ALREADY RUNNING".into()));
        }
    }
    state.sync_bar_update();
    true
}

fn update_confirmation_input(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    use crate::update::ConfirmationAction;
    if state.update.confirmation().is_none() {
        return false;
    }
    match event {
        Event::Button { name, state: button } => {
            let action = state
                .update
                .confirmation_button(state.core.pad_family(), *name, *button);
            match action {
                ConfirmationAction::ApplyUpdate => effects.push(Effect::ApplyUpdate),
                ConfirmationAction::ApplyRollback => effects.push(Effect::ApplyRollback),
                ConfirmationAction::Cancelled | ConfirmationAction::Consumed => {}
            }
            state.sync_bar_update();
            true
        }
        Event::Speech { .. } => true,
        Event::Focus { .. } | Event::Tick { .. } => false,
    }
}

fn bar_update_input(state: &mut State, event: &Event, dictation: bool) -> bool {
    if dictation || (!state.update.chip_focused() && (state.keyboard.is_open() || state.mouse.active())) {
        return false;
    }
    let Event::Button { name, state: button } = event else {
        return false;
    };
    if state.core.push_to_talk(*name) {
        return false;
    }
    let action = state
        .update
        .bar_button(state.core.pad_family(), state.core.level(), *name, *button);
    state.sync_bar_update();
    action == crate::update::BarAction::Consumed
}

fn launcher_event(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let consumed = launcher_step(state, event, effects);
    if let Some(usage) = state
        .launcher
        .as_mut()
        .and_then(crate::launcher::Launcher::take_usage)
    {
        effects.push(Effect::LauncherUsed(usage));
    }
    consumed
}

fn launcher_step(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let family = state.core.pad_family();
    let Some(launcher) = state
        .launcher
        .as_mut()
        .filter(|launcher| launcher.list().is_open())
    else {
        return false;
    };
    match event {
        Event::Tick { elapsed } => {
            if let Some(index) = launcher.tick(*elapsed) {
                effects.push(Effect::ChooseLauncher(index));
            }
            false
        }
        Event::Speech { text } => {
            launcher.stop_timer();
            launcher.replace();
            let request = crate::unit_verbs::launcher_request(text.as_str()).unwrap_or_else(|| {
                crate::unit_verbs::LauncherRequest {
                    kind: crate::unit_verbs::DestinationKind::Application,
                    query: text.as_str().into(),
                }
            });
            effects.push(Effect::OpenLauncher(request));
            true
        }
        Event::Button { name, state: button } => {
            if state.core.push_to_talk(*name) {
                launcher.stop_timer();
                return false;
            }
            let own = [
                family.button(crate::pad::Role::Confirm),
                family.button(crate::pad::Role::Back),
                ButtonName::DpadUp,
                ButtonName::DpadDown,
            ];
            // View passes through so its double tap toggles mouse mode with the
            // launcher open; the invitation also leaves menus and shortcuts working.
            if !own.contains(name) && (launcher.is_invitation() || *name == ButtonName::Select) {
                return false;
            }
            if *button == ButtonState::Pressed && !state.choice_buttons.contains(name) {
                state.choice_buttons.push(*name);
                if *name == family.button(crate::pad::Role::Confirm) {
                    if let Some(index) = launcher.confirm() {
                        effects.push(Effect::ChooseLauncher(index));
                    }
                } else if *name == family.button(crate::pad::Role::Back) {
                    launcher.cancel();
                } else if *name == ButtonName::DpadUp {
                    launcher.move_selection(false);
                } else if *name == ButtonName::DpadDown {
                    launcher.move_selection(true);
                }
            }
            true
        }
        Event::Focus { .. } => false,
    }
}

fn choice_input(state: &mut State, event: &Event) -> bool {
    let family = state.core.pad_family();
    let Some(choice) = state.choice.as_mut() else {
        return false;
    };
    match event {
        Event::Button { name, state: button } => {
            if state.core.push_to_talk(*name) {
                return false;
            }
            if *button == ButtonState::Pressed && !state.choice_buttons.contains(name) {
                state.choice_buttons.push(*name);
                choice.press(*name, family);
            }
            true
        }
        Event::Speech { .. } => true,
        Event::Focus { .. } | Event::Tick { .. } => false,
    }
}

fn choice_list_input(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let Event::Button { name, state: button } = event else {
        if let Event::Speech { text } = event
            && !state.capture.commands.is_empty()
            && crate::tool_words::tool_word(text.as_str()).is_some()
        {
            state.capture.commands.clear();
            state.choice_list = None;
            return false;
        }
        return state.choice_list_open() && matches!(event, Event::Speech { .. });
    };
    if !state.choice_list_open() {
        return false;
    }
    if !state.capture.commands.is_empty() && state.core.push_to_talk(*name) {
        return false;
    }
    if *button == ButtonState::Pressed && !state.choice_buttons.contains(name) {
        state.choice_buttons.push(*name);
        let family = state.core.pad_family();
        let outcome = state.choice_list.as_mut().map(|list| {
            if *name == family.button(crate::pad::Role::Back) {
                list.cancel();
            } else if *name == family.button(crate::pad::Role::Confirm) || *name == ButtonName::Start {
                list.confirm();
            } else if *name == ButtonName::DpadUp {
                list.move_selection(false);
            } else if *name == ButtonName::DpadDown {
                list.move_selection(true);
            }
            list.outcome()
        });
        finish_capture_choice(state, outcome, effects);
    }
    true
}

fn finish_capture_choice(
    state: &mut State,
    outcome: Option<crate::choice_list::Outcome>,
    effects: &mut Vec<Effect>,
) {
    if state.capture.commands.is_empty() {
        return;
    }
    match outcome {
        Some(crate::choice_list::Outcome::Picked(crate::choice_list::Choice::Candidate(index))) => {
            let commands = core::mem::take(&mut state.capture.commands);
            state.choice_list = None;
            if let Some(&command) = commands.get(index) {
                effects.push(Effect::RunMenuCommand(command));
            }
        }
        Some(crate::choice_list::Outcome::Cancelled) => {
            state.capture.commands.clear();
            state.choice_list = None;
        }
        Some(
            crate::choice_list::Outcome::Pending
            | crate::choice_list::Outcome::Picked(crate::choice_list::Choice::Create),
        )
        | None => {}
    }
}

fn secret_input(state: &mut State, event: &Event) -> bool {
    if state.secret_prompt != SecretPrompt::Visible || lower_view_owns_pad(state) {
        return false;
    }
    let Event::Button { name, state: button } = event else {
        return false;
    };
    if *name != state.core.pad_family().button(crate::pad::Role::Confirm) || state.core.push_to_talk(*name) {
        return false;
    }
    queue_secret_confirmation(state, *button, event.clone());
    true
}

fn help_overlay_input(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    if !state.help_overlay_open() {
        return false;
    }
    match event {
        Event::Speech { text } => {
            if crate::tool_words::tool_word(text.as_str()) == Some(crate::tool_words::ToolWord::WhatCanISay) {
                open_help_overlay(state);
                return true;
            }
            // Any other spoken command closes the reference overlay and routes normally.
            state.help_overlay = None;
            false
        }
        Event::Button { name, state: button } => help_overlay_button(state, *name, *button, effects),
        Event::Tick { .. } | Event::Focus { .. } => false,
    }
}

fn help_overlay_button(
    state: &mut State,
    name: ButtonName,
    button: ButtonState,
    effects: &mut Vec<Effect>,
) -> bool {
    if state.core.push_to_talk(name) {
        return false;
    }
    if button != ButtonState::Pressed || state.help_buttons.contains(&name) {
        return true;
    }
    state.help_buttons.push(name);
    let family = state.core.pad_family();
    if name == family.button(crate::pad::Role::Back) {
        state.help_overlay = None;
    } else if name == family.button(crate::pad::Role::Confirm) {
        confirm_help_overlay(state, effects);
    } else if let Some(overlay) = &mut state.help_overlay {
        step_help_overlay(overlay, name);
    }
    true
}

fn confirm_help_overlay(state: &mut State, effects: &mut Vec<Effect>) {
    let target = state.help_overlay.as_ref().map_or(
        crate::help_overlay::Target::None,
        crate::help_overlay::HelpOverlay::confirm_target,
    );
    match target {
        crate::help_overlay::Target::Action(action) => {
            state.help_overlay = None;
            effects.push(Effect::Apply(action));
        }
        crate::help_overlay::Target::Speech(phrase) => {
            state.help_overlay = None;
            if let Ok(text) = tehuti_protocol::Text::new(phrase) {
                effects.push(Effect::Handle(Event::Speech { text }));
            }
        }
        crate::help_overlay::Target::None => {}
    }
}

fn step_help_overlay(overlay: &mut crate::help_overlay::HelpOverlay, name: ButtonName) {
    match name {
        ButtonName::DpadUp => overlay.step_entry(false),
        ButtonName::DpadDown => overlay.step_entry(true),
        ButtonName::DpadLeft => overlay.step_group(false),
        ButtonName::DpadRight => overlay.step_group(true),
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
        | ButtonName::Paddle4 => {}
    }
}

fn lower_view_owns_pad(state: &State) -> bool {
    state.help_overlay_open()
        || state.choice_list_open()
        || state.settings.open
        || state.keyboard.is_open()
        || state.mouse.active()
}

fn queue_secret_confirmation(state: &mut State, button: ButtonState, event: Event) {
    if let Some(frame) = state.frames.last_mut() {
        frame.tasks.push_front(Task::ConfirmSecret(button, event));
        frame
            .tasks
            .push_front(Task::ConfirmPressed(button == ButtonState::Pressed));
    }
}

fn settings_input_layer(
    state: &mut State,
    event: &Event,
    dictation: bool,
    effects: &mut Vec<Effect>,
) -> bool {
    if dictation || state.core.menu().is_some() {
        return false;
    }
    settings_event(state, event, effects)
}

fn password_suppresses(state: &State, event: &Event) -> bool {
    state.keyboard.password_field_active()
        && (matches!(event, Event::Button { name, .. } if state.core.push_to_talk(*name))
            || matches!(event, Event::Speech { .. }))
}

fn mouse_event(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    if !state.mouse.button(event, effects) {
        return false;
    }
    if effects
        .iter()
        .any(|effect| matches!(effect, Effect::MouseMode(_)))
        && let Some(frame) = state.frames.last_mut()
    {
        frame.tasks.push_front(Task::Speech(SpeechInput::Cancel));
    }
    if let Some(actions) = crate::escape_chord(&mut state.core, event) {
        effects.extend(actions.into_iter().map(Effect::Apply));
    }
    true
}

fn passthrough_controller(state: &mut State, event: Event, effects: &mut Vec<Effect>) {
    if crate::menu_button_release(&mut state.core, &event)
        || system_menu(state, &event, effects)
        || capture_chord(state, &event, effects)
    {
        return;
    }
    if state.keyboard.password_field_active() && matches!(event, Event::Speech { .. }) {
        effects.push(Effect::PasswordSpeechIgnored);
        return;
    }
    if let Event::Button { .. } = &event {
        let held = passthrough_talk_held(state);
        if held != state.passthrough_ptt {
            state.passthrough_ptt = held;
            if state.keyboard.password_field_active() {
                effects.push(Effect::PasswordSpeechIgnored);
                return;
            }
            speech(
                state,
                if held {
                    SpeechInput::Press
                } else {
                    SpeechInput::Release
                },
                effects,
            );
        }
    }
    if sound_chord(state, &event, effects) {
        return;
    }
    if tool_word_input(state, &event, effects) {
        return;
    }
    if let Event::Button { name, state: button } = &event
        && matches!(
            crate::ownership::owner(&state.core.ownership_view(false), *name, (*button).into()),
            crate::ownership::Owner::Talk(_)
        )
    {
        return;
    }
    route_event(state, event, effects);
}

fn passthrough_talk_held(state: &State) -> bool {
    state.core.talk_held(&state.passthrough_buttons)
}

fn controller(state: &mut State, event: Event, effects: &mut Vec<Effect>) {
    if let Event::Button { name, state: button } = &event {
        let was_held = state.passthrough_buttons.contains(name);
        state.passthrough_buttons.retain(|held| held != name);
        if *button == ButtonState::Pressed {
            state.passthrough_buttons.push(*name);
        }
        if state.core.passthrough_context()
            && !state.overlay_owns_pad()
            && takeback_button(state, *name, *button, was_held, effects)
        {
            return;
        }
    }
    routed_controller(state, event, effects);
}

fn takeback_button(
    state: &mut State,
    name: ButtonName,
    button: ButtonState,
    was_held: bool,
    effects: &mut Vec<Effect>,
) -> bool {
    if name != ButtonName::Select {
        if matches!(state.takeback, Takeback::Holding(_)) {
            state.takeback = Takeback::Idle;
        }
        return false;
    }
    if button == ButtonState::Released {
        return takeback_release(state, effects);
    }
    if !was_held && state.passthrough_buttons.len() == 1 {
        state.takeback = Takeback::Holding(Duration::ZERO);
    }
    !matches!(state.takeback, Takeback::Idle)
}

fn takeback_release(state: &mut State, effects: &mut Vec<Effect>) -> bool {
    match core::mem::take(&mut state.takeback) {
        Takeback::Fired => true,
        Takeback::Holding(_) if state.core.passthrough() => {
            passthrough_view_talk(state);
            true
        }
        Takeback::Holding(_) => {
            routed_controller(
                state,
                Event::Button {
                    name: ButtonName::Select,
                    state: ButtonState::Pressed,
                },
                effects,
            );
            false
        }
        Takeback::Idle => false,
    }
}

fn passthrough_view_talk(state: &mut State) {
    if state.core.talk_buttons().0 == [ButtonName::Select]
        && !state.keyboard.password_field_active()
        && let Some(frame) = state.frames.last_mut()
    {
        frame.tasks.push_front(Task::Speech(SpeechInput::Release));
        frame.tasks.push_front(Task::Speech(SpeechInput::Press));
    }
}

fn system_voice_request(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    !password_suppresses(state, event)
        && (capture_event(state, event, effects)
            || (!state.keyboard.is_open() && update_phrase(state, event, effects)))
}

fn release_overlay_button(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let Event::Button {
        name,
        state: ButtonState::Released,
    } = event
    else {
        return false;
    };
    let quick_info = state.quick_info.release_button(*name);
    let is_held = state.choice_buttons.contains(name)
        || state.adjuster_buttons.contains(name)
        || state.help_buttons.contains(name)
        || state.bar_buttons.contains(name);
    if !is_held && !quick_info {
        return false;
    }
    if state.adjuster_buttons.contains(name)
        && let Some(gauge) = &mut state.adjuster
    {
        gauge.release_button(*name);
    }
    state.adjuster_buttons.retain(|held| held != name);
    state.choice_buttons.retain(|held| held != name);
    state.help_buttons.retain(|held| held != name);
    state.bar_buttons.retain(|held| held != name);
    let _consumed = settings_event(state, event, effects);
    true
}

fn passthrough_system_phrase(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let dictation = state.keyboard.is_open() && matches!(event, Event::Speech { .. });
    adjuster_phrase(state, event, dictation, effects)
        || help_overlay_phrase(state, event, dictation)
        || sound_phrase(state, event, dictation, effects)
        || quick_info_phrase(state, event, false, effects)
        || mode_toggle_phrase(state, event, dictation, effects)
}

fn routed_controller(state: &mut State, event: Event, effects: &mut Vec<Effect>) {
    if system_voice_request(state, &event, effects) {
        return;
    }
    // Released here, before any layer that consumes the release, so a held key never sticks.
    if let Event::Button {
        name,
        state: ButtonState::Released,
    } = event
        && let Some(release) = state.core.release_held_button(name)
    {
        effects.push(Effect::Apply(release));
    }
    if release_overlay_button(state, &event, effects) {
        return;
    }
    if state.core.passthrough() {
        if passthrough_system_phrase(state, &event, effects) {
            return;
        }
        if !state.overlay_owns_pad() {
            passthrough_controller(state, event, effects);
            return;
        }
    }
    if reserved_input(state, &event, effects) {
        return;
    }
    let Some(frame) = state.frames.last_mut() else {
        return;
    };
    match event {
        Event::Button { name, state: button }
            if state.core.chord_owner(name, button.into()) == Some(crate::ownership::Why::GuideDpadChord) =>
        {
            if let Some(actions) = crate::escape_chord(&mut state.core, &event) {
                effects.extend(actions.into_iter().map(Effect::Apply));
            }
        }
        Event::Button { name, state: button } if state.core.push_to_talk(name) => {
            frame.tasks.push_front(Task::Speech(match button {
                ButtonState::Pressed => SpeechInput::Press,
                ButtonState::Released => SpeechInput::Release,
            }));
        }
        Event::Button { name, state: button }
            if name == state.core.pad_family().button(crate::pad::Role::Confirm) =>
        {
            frame.tasks.push_front(Task::ConfirmSecret(button, event));
            frame
                .tasks
                .push_front(Task::ConfirmPressed(button == ButtonState::Pressed));
        }
        Event::Button { .. } | Event::Focus { .. } | Event::Tick { .. } | Event::Speech { .. } => {
            frame.tasks.push_front(Task::Route(event));
        }
    }
}

/// The open keyboard takes speech as dictation and most buttons; "keyboard" opens it.
fn keyboard(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    if keyboard_opening(state, event) {
        return true;
    }
    match event {
        Event::Speech { text } if state.keyboard.is_open() => {
            state.keyboard.dictate(text.as_str());
            state.core.keyboard_feedback("Dictated");
            true
        }
        Event::Speech { .. } if tool_word_input(state, event, effects) => true,
        Event::Button {
            name: ButtonName::Start,
            ..
        } if state.keyboard.is_open() || state.keyboard.holds(ButtonName::Start) => {
            keyboard_start(state, event, effects)
        }
        Event::Button { name, state: button } => {
            let shoulders_move_caret = state.core.level() == crate::Level::App;
            let response = state.keyboard.button(*name, *button, shoulders_move_caret);
            if response == crate::keyboard::Response::StopTalking {
                if let Some(frame) = state.frames.last_mut() {
                    frame.tasks.push_front(Task::Speech(SpeechInput::Release));
                }
                return true;
            }
            send_response(response, effects)
        }
        Event::Speech { .. } | Event::Focus { .. } | Event::Tick { .. } => false,
    }
}

/// Runs a built-in tool word before any plugin sees the speech.
fn tool_word_input(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    use crate::tool_words::{ToolWord, tool_word};
    let Event::Speech { text } = event else {
        return false;
    };
    let tool = tool_word(text.as_str());
    if tool.is_some() && state.core.passthrough() {
        state.tool_pad = ToolPad::Held;
    }
    match tool {
        Some(ToolWord::Keyboard) => {
            state.keyboard.open();
            state.core.keyboard_feedback("Keyboard");
            true
        }
        Some(ToolWord::MouseMode) => {
            state.mouse.toggle(effects);
            true
        }
        Some(ToolWord::WhatCanISay) => {
            open_help_overlay(state);
            true
        }
        None => false,
    }
}

fn keyboard_start(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    if let Some(actions) = crate::escape_chord(&mut state.core, event) {
        effects.extend(actions.into_iter().map(Effect::Apply));
    }
    let guide_held = state.core.guide_held();
    let response = state.keyboard.button(ButtonName::Start, start_state(event), true);
    if guide_held {
        state.keyboard.cancel_send();
    } else if start_state(event) == ButtonState::Pressed && state.core.push_to_talk(ButtonName::Start) {
        state.keyboard.arm_start_dictation();
    }
    if response == crate::keyboard::Response::StopTalking
        && let Some(frame) = state.frames.last_mut()
    {
        frame.tasks.push_front(Task::Speech(SpeechInput::Release));
    }
    send_response(response, effects)
}

fn keyboard_opening(state: &mut State, event: &Event) -> bool {
    let Event::Button { name, state: button } = event else {
        return false;
    };
    if state.opening_button == Some(*name) {
        if *button == ButtonState::Released {
            state.opening_button = None;
        }
        return true;
    }
    if configured_keyboard_press(state, *name, *button) {
        state.opening_button = Some(*name);
        state.keyboard.open();
        return true;
    }
    false
}

fn configured_keyboard_press(state: &State, name: ButtonName, button: ButtonState) -> bool {
    let (mode, opening) = state.core.keyboard_config();
    let opens = if state.core.level() == crate::Level::Columns {
        name == state.core.pad_family().button(crate::pad::Role::Keyboard)
    } else {
        (state.text_field || state.keyboard.terminal() || mode == tehuti_protocol::OnTextField::Open)
            && mode != tehuti_protocol::OnTextField::Off
            && name == opening
    };
    !state.keyboard.is_open() && opens && button == ButtonState::Pressed
}

const fn start_state(event: &Event) -> ButtonState {
    match event {
        Event::Button { state, .. } => *state,
        Event::Focus { .. } | Event::Tick { .. } | Event::Speech { .. } => ButtonState::Released,
    }
}

/// True when the keyboard consumed the button; a send becomes a text action.
fn send_response(response: crate::keyboard::Response, effects: &mut Vec<Effect>) -> bool {
    match response {
        crate::keyboard::Response::Pass => false,
        crate::keyboard::Response::Consumed | crate::keyboard::Response::StopTalking => true,
        crate::keyboard::Response::Send(draft) => {
            if let Ok(text) = tehuti_protocol::Text::new(draft) {
                effects.push(Effect::Apply(Action::Text { text }));
            }
            true
        }
        crate::keyboard::Response::Chord(draft, chord) => {
            if !draft.is_empty()
                && let Ok(text) = tehuti_protocol::Text::new(draft)
            {
                effects.push(Effect::Apply(Action::Text { text }));
            }
            effects.push(Effect::Chord(chord));
            true
        }
    }
}

fn speech(state: &mut State, input: SpeechInput, effects: &mut Vec<Effect>) {
    let transcript = if let SpeechInput::Transcript { session, text } = &input {
        Some((*session, text.clone()))
    } else {
        None
    };
    let (next, speech) = state.core.capture(core::mem::take(&mut state.speech), input);
    state.speech = next;
    if let Some((session, text)) = transcript {
        effects.push(Effect::TranscriptReceived {
            session,
            text,
            admitted: !speech.is_empty(),
        });
    }
    for effect in speech.into_iter().rev() {
        if let Some(frame) = state.frames.last_mut() {
            frame.tasks.push_front(Task::SpeechEffect(effect));
        }
    }
}

#[cfg(test)]
mod tests;
