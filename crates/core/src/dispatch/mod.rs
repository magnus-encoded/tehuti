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
mod listening;
pub(crate) mod preview;
pub mod transcript;
pub use crate::pad::Origin;
pub use input_settings::{
    CONTROLLER_ROW, CONTROLLER_SETTINGS_ROW, ControllerChoice, ControllerInfo, DEADZONE_STEPS,
    DEFAULT_DEADZONE, InputSettings, MICROPHONE_ROW, MicKind, Microphone, MicrophoneChoice, PadKind,
    REMOTE_ROW, RelayState, SPEECH_ENGINE_ROW, SPEECH_LOCATION_ROW, SpeechEngine, SpeechLocation,
    TALK_OPTIONS,
};
pub use listening::{button_label, can_learn};

mod test_speech;
pub use test_speech::{GuideStep, TEST_SAMPLES, TestSpeech};
mod settings;
pub use settings::{Category, Page, Settings};
mod updates_page;
pub use updates_page::{UpdatesPage, UpdatesRow};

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
    /// Reply to an audio output selection.
    AudioOutputSelected(Result<crate::sound::AudioOutput, String>),
    /// Reply to [`Effect::ListAudioOutputs`].
    AudioOutputs(Result<Vec<crate::sound::AudioOutput>, String>),
    /// Hardware brightness reading, or `None` when a read or write fails.
    Brightness(Option<u8>),
    /// Reply to [`Effect::ReadWindowSize`]: the focused window's size in millionths of the screen.
    WindowSize(Option<u32>),
    Adjusters(Vec<(usize, tehuti_protocol::Adjuster)>),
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
    BarCorner(crate::bar_corner::Corner),
    UpdateChannel(crate::update::Channel),
    ModalityLog(bool),
    Wallpapers {
        names: Vec<String>,
        locked: Vec<bool>,
        current: usize,
    },
    /// The connected pads and their labels, in device path order.
    Controllers(Vec<ControllerInfo>),
    ControllerBindings(std::collections::BTreeMap<String, ButtonName>),
    PressedButtons(std::collections::BTreeMap<String, ButtonName>),
    /// The saved stick deadzones by pad id, in thousandths.
    ControllerDeadzones(std::collections::BTreeMap<String, u16>),
    /// The saved stick rest offsets by pad id: X, Y, right X, right Y, in thousandths of half travel.
    ControllerRecentres(std::collections::BTreeMap<String, [i16; 4]>),
    ActiveController(String),
    /// Reply to [`Effect::ListMicrophones`]: the capture sources found.
    Microphones(Vec<Microphone>),
    /// Reply to [`Effect::ListRemoteHosts`]: the online hosts that could send a microphone.
    RemoteHosts(Vec<String>),
    SpeechRouting {
        location: SpeechLocation,
        remote_languages: Vec<String>,
    },
    /// The saved input choices, read at startup.
    InputChoices {
        controller: ControllerChoice,
        microphone: MicrophoneChoice,
        speech_engine: SpeechEngine,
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
    GuideChord {
        button: ButtonName,
        ran: bool,
    },
    ChooseLauncher(usize),
    /// A launcher use ended; the compositor logs it.
    LauncherUsed(crate::launcher::Usage),
    OpenLauncher(crate::unit_verbs::LauncherRequest),
    ConfigureCurrentContext {
        app_id: Option<String>,
    },
    AdjusterValue {
        plugin: usize,
        name: String,
        value: i32,
        finished: bool,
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
    LayoutCommand(crate::adjuster::StackStep),
    Desktop(crate::desktop::DesktopAction),
    Playback(crate::phrases::Playback),
    SetVolume(u8),
    /// Sets default audio sink mute state ("mute" / "unmute").
    SetMute(bool),
    /// Toggles default audio sink mute (`Guide + West`).
    ToggleMute,
    /// Sets default audio source mute state ("microphone mute" / "microphone on").
    SetMicrophoneMute(bool),
    /// Toggles default audio source mute (`Guide + North`).
    ToggleMicrophoneMute,
    /// Lists audio outputs for the shared choice overlay.
    ListAudioOutputs,
    /// Switches to the exact node picked from the audio output choice.
    SelectAudioOutputId(u32),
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
    SettingsBarCorner(crate::bar_corner::Corner),
    SetUpdateChannel(crate::update::Channel),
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
    SettingsSpeechEngine(SpeechEngine),
    SettingsSpeechLocation(SpeechLocation),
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
    RetrySpeech,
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
    ZoomRepeat(Action),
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
        number: Option<u64>,
    },
    SpeechRouted {
        number: Option<u64>,
        said: transcript::Said,
        outcome: preview::SpeechOutcome,
    },
    SaveDestination {
        name: String,
    },
    /// Runs `tehuti-update` after confirmation.
    ApplyUpdate,
    /// Runs `tehuti-update --rollback` after confirmation.
    ApplyRollback,
    RestartIntoUpdate,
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
    guide_chord: Option<(ButtonName, bool)>,
    transcript: transcript::Held,
    before: Vec<Overlay>,
    spoken: Vec<Effect>,
    ignored: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Takeback {
    #[default]
    Idle,
    Holding(Duration),
    Fired,
}

const SHORTEST_TAKE: Duration = Duration::from_millis(300);
const SECOND_TAP_WINDOW: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Take {
    #[default]
    Idle,
    Held(Duration),
    AfterOwnHold,
    ViewTapped {
        session: u64,
        since: Duration,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Recording {
    #[default]
    Idle,
    Active,
}

impl Recording {
    const fn command(self) -> crate::menu::Command {
        match self {
            Self::Idle => crate::menu::Command::StartRecording,
            Self::Active => crate::menu::Command::StopRecording,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsChoice {
    Restart,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    core: crate::State,
    speech: SpeechState,
    take: Take,
    take_pad: Option<String>,
    mouse: mouse::State,
    keyboard: crate::keyboard::Keyboard,
    tool_pad: ToolPad,
    text_field: bool,
    terminal_field: bool,
    opening_button: Option<ButtonName>,
    passthrough_buttons: Vec<ButtonName>,
    passthrough_ptt: bool,
    record_presses: Vec<(ButtonName, RecordPress)>,
    focus_gap: FocusGap,
    /// Buttons held when a focus gap gave the pad back; their releases reach nothing.
    gap_held: Vec<ButtonName>,
    takeback: Takeback,
    frames: Vec<Frame>,
    settings: Settings,
    launcher: Option<crate::launcher::Launcher>,
    choice_list: Option<crate::choice_list::List>,
    choice: Option<crate::choice::Open>,
    mapping_choice: Option<crate::Confirmation>,
    audio_choice: Option<sound::OutputChoice>,
    capture_choice: Option<[crate::menu::Command; 3]>,
    settings_choice: Option<SettingsChoice>,
    recording: Recording,
    /// The right stick's last vertical sample; ticks scroll an open choice list with it.
    choice_stick: i16,
    choice_buttons: Vec<ButtonName>,
    overlay_stack: Vec<Overlay>,
    secret_prompt: SecretPrompt,
    adjuster: Option<crate::adjuster::Gauge>,
    pending_read: crate::adjuster::PendingRead,
    adjusters: Vec<(usize, tehuti_protocol::Adjuster)>,
    adjuster_buttons: Vec<ButtonName>,
    /// The left stick's last vertical sample, so a gauge opens already moving.
    adjuster_stick: i16,
    update: crate::update::UpdateState,
    quick_info: crate::quick_info::QuickInfo,
    command_overlay: Option<crate::command_overlay::Selection>,
    command_overlay_buttons: Vec<ButtonName>,
    admitted: Vec<transcript::Held>,
    resolving: transcript::Held,
    next_transcript: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RecordPress {
    Action,
    Talk(Vec<ButtonName>),
    Ignored,
}

impl State {
    /// The shoulder represented by a hardware function key (Linux key code).
    #[must_use]
    pub const fn keyboard_shoulder(code: u32) -> Option<ButtonName> {
        match code {
            59 => Some(ButtonName::LeftBumper),
            88 => Some(ButtonName::RightBumper),
            _ => None,
        }
    }

    /// Whether dispatch would take this shoulder from the application.
    #[must_use]
    pub fn takes_keyboard_shoulder(&self, name: ButtonName, plugin_active: bool) -> bool {
        let mut view = self.core.ownership_view(plugin_active);
        view.held_buttons.clone_from(&self.passthrough_buttons);
        (!pad_passed_through(self) && !open_overlays(self).is_empty())
            || !matches!(
                crate::ownership::owner(&view, name, crate::ownership::Phase::Pressed,),
                crate::ownership::Owner::App | crate::ownership::Owner::Dropped
            )
    }

    #[must_use]
    pub fn new(core: crate::State) -> Self {
        Self {
            core,
            speech: SpeechState::default(),
            take: Take::Idle,
            take_pad: None,
            mouse: mouse::State::default(),
            keyboard: crate::keyboard::Keyboard::default(),
            tool_pad: ToolPad::default(),
            text_field: false,
            terminal_field: false,
            opening_button: None,
            passthrough_buttons: Vec::new(),
            passthrough_ptt: false,
            record_presses: Vec::new(),
            focus_gap: FocusGap::Idle,
            gap_held: Vec::new(),
            takeback: Takeback::Idle,
            frames: Vec::new(),
            settings: Settings::default(),
            launcher: None,
            choice_list: None,
            choice: None,
            mapping_choice: None,
            audio_choice: None,
            capture_choice: None,
            settings_choice: None,
            recording: Recording::Idle,
            choice_stick: 0,
            choice_buttons: Vec::new(),
            overlay_stack: Vec::new(),
            secret_prompt: SecretPrompt::Hidden,
            adjuster: None,
            pending_read: crate::adjuster::PendingRead::Idle,
            adjusters: Vec::new(),
            adjuster_buttons: Vec::new(),
            adjuster_stick: 0,
            update: crate::update::UpdateState::default(),
            quick_info: crate::quick_info::QuickInfo::default(),
            command_overlay: None,
            command_overlay_buttons: Vec::new(),
            admitted: Vec::new(),
            resolving: transcript::Held::default(),
            next_transcript: 0,
        }
    }

    #[must_use]
    pub fn command_overlay(&self) -> Option<crate::command_overlay::CommandOverlay> {
        let selection = self.command_overlay?;
        Some(crate::command_overlay::CommandOverlay::from_selection(
            self.core.command_overlay_groups(),
            self.core.pad_family(),
            selection,
        ))
    }

    /// The quick info item currently displayed, if any.
    #[must_use]
    pub const fn quick_info(&self) -> Option<crate::quick_info::InfoItem> {
        self.quick_info.shown()
    }

    #[must_use]
    pub fn overlay_owns_pad(&self) -> bool {
        self.core.menu().is_some()
            || !self.core.menu_buttons.is_empty()
            || self.settings.test_speech.is_some()
            || self.settings.listening_pad().is_some()
            || self.update.confirmation().is_some()
            || self.command_overlay.is_some()
            || !self.command_overlay_buttons.is_empty()
            || self.adjuster.is_some()
            || self.pending_read.is_pending()
            || self.audio_choice.is_some()
            || self.mapping_choice.is_some()
            || !self.choice_buttons.is_empty()
            || (self.tool_pad == ToolPad::Held
                && (self.settings.open || self.keyboard.is_open() || self.mouse.active()))
    }

    #[must_use]
    pub fn approval_pending(&self) -> bool {
        self.secret_prompt_visible()
            || self.choice_open()
            || self.update.confirmation().is_some()
            || self.core.menu().is_some()
            || self.settings.remaining.is_some()
            || (self.settings.open
                && (self.settings.updates.pending.is_some() || self.settings.input.pending_disable.is_some()))
    }

    #[must_use]
    pub fn set_settings_open(&mut self, open: bool) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.settings.open != open {
            self.settings.toggle(&mut effects);
            if self.core.passthrough() && open {
                self.tool_pad = ToolPad::Held;
            }
        }
        effects
    }

    pub const fn set_recording(&mut self, recording: bool) {
        self.recording = if recording {
            Recording::Active
        } else {
            Recording::Idle
        };
    }

    #[must_use]
    pub const fn update(&self) -> &crate::update::UpdateState {
        &self.update
    }

    /// Overlay prompt for a pending update or rollback confirmation, when open.
    #[must_use]
    pub fn update_confirmation_text(&self) -> Option<String> {
        self.update.confirmation_text(self.core.pad_family())
    }

    fn open_updates(&mut self, phrase: crate::update::Phrase, effects: &mut Vec<Effect>) {
        let row = match phrase {
            crate::update::Phrase::Update => UpdatesRow::Install,
            crate::update::Phrase::PreviousVersion => UpdatesRow::PreviousVersion,
        };
        self.settings.open_updates(row, effects);
        self.sync_bar_update();
    }

    /// # Errors
    /// Refuses a missing release or an update already in progress.
    pub fn open_update_confirmation(
        &mut self,
        phrase: crate::update::Phrase,
    ) -> Result<Vec<Effect>, &'static str> {
        use crate::update::{Phrase, RequestOutcome};
        if self.update.running() {
            return Err("update already running");
        }
        match phrase {
            Phrase::Update => {
                if self.update.request_update(false) != RequestOutcome::Prompted {
                    return Err("no update available");
                }
            }
            Phrase::PreviousVersion if self.update.previous().is_none() => {
                return Err("no previous version");
            }
            Phrase::PreviousVersion => {}
        }
        let mut effects = Vec::new();
        self.open_updates(phrase, &mut effects);
        if phrase == Phrase::PreviousVersion {
            self.settings.updates.prompt_rollback();
        }
        if self.core.passthrough() {
            self.tool_pad = ToolPad::Held;
        }
        release_on_open(self, &mut effects);
        Ok(effects)
    }

    fn sync_bar_update(&mut self) {
        let marked = self.update.available().is_some();
        self.core.set_bar_update_marker(marked);
        self.settings.updates.sync(&self.update);
    }

    #[must_use]
    pub const fn adjuster(&self) -> Option<&crate::adjuster::Gauge> {
        self.adjuster.as_ref()
    }

    #[must_use]
    pub const fn capture(&self) -> &SpeechState {
        &self.speech
    }

    #[must_use]
    pub const fn core(&self) -> &crate::State {
        &self.core
    }

    pub const fn core_mut(&mut self) -> &mut crate::State {
        &mut self.core
    }

    pub fn replace_contexts(&mut self, contexts: Vec<tehuti_protocol::Context>) {
        self.core.replace_contexts(contexts);
        if self
            .adjuster
            .as_ref()
            .is_some_and(crate::adjuster::Gauge::is_zoom)
            && self.core.focused_zoom().is_none()
        {
            self.adjuster = None;
        }
        if let Some(gauge) = &self.adjuster {
            self.core.bar.set_ticker(Some(crate::ticker::adjuster_entries(
                gauge,
                self.core.pad_family(),
                self.core.focused_zoom(),
            )));
        }
    }

    /// Whether a transcript maps to nothing; see [`crate::speech_falls_through`].
    #[must_use]
    pub fn speech_falls_through(&self, phrase: &str) -> bool {
        preview::falls_through(self, phrase)
    }

    fn unmapped_speech(&self, phrase: &str) -> bool {
        !self.handles_built_in_speech(phrase) && crate::speech_falls_through(&self.core, phrase)
    }

    fn launcher_request(&self, phrase: &str) -> Option<crate::unit_verbs::LauncherRequest> {
        crate::unit_verbs::launcher_request(phrase).or_else(|| {
            let query = crate::phrases::installed_app_query(phrase, &self.core.app_queries)?;
            self.unmapped_speech(phrase)
                .then_some(crate::unit_verbs::LauncherRequest {
                    kind: crate::unit_verbs::DestinationKind::Application,
                    query,
                })
        })
    }

    fn handles_built_in_speech(&self, phrase: &str) -> bool {
        if crate::tool_words::tool_word(phrase).is_some()
            || adjustment::is_adjuster_phrase(self, phrase)
            || crate::unit_verbs::new_request(phrase).is_some()
            || crate::phrases::saved_destination_name(phrase).is_some()
            || crate::spoken_keys::actions(phrase).is_some()
            || crate::phrases::TEST_SPEECH.matches_sentence(phrase, crate::dictation::FINAL_PUNCTUATION)
            || crate::phrases::WALLPAPERS.matches_sentence(phrase, &['.'])
            || crate::words_to_type(phrase).is_some()
        {
            return true;
        }
        if self.core.level() == crate::Level::App {
            let normalized = tehuti_protocol::normalize_phrase(phrase);
            return crate::phrases::TAB_LEFT.matches(&normalized)
                || crate::phrases::TAB_RIGHT.matches(&normalized);
        }
        false
    }

    /// The phrases a model may choose from for a transcript that matches nothing; see
    /// [`crate::unmatched_speech_commands`].
    #[must_use]
    pub fn unmatched_speech_commands(&self, phrase: &str) -> Option<Vec<String>> {
        if !self.speech_falls_through(phrase) {
            return None;
        }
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
        self.core.set_dictation_surrounding(
            surrounding
                .as_ref()
                .map(|(text, cursor, anchor)| (text.as_str(), *cursor, *anchor)),
        );
        self.keyboard.set_surrounding(surrounding);
    }

    pub const fn set_text_field_lines(&mut self, lines: crate::dictation::FieldLines) {
        self.core.set_dictation_lines(lines);
    }

    #[must_use]
    pub const fn settings(&self) -> &Settings {
        &self.settings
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

    pub fn dismiss_choice(&mut self, question: &crate::choice::Choice) {
        if self.choice().is_some_and(|open| open.choice() == question) {
            self.choice = None;
        }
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

fn prepare_input(state: &mut State, input: &Input) {
    if matches!(
        input,
        Input::Event {
            event: Event::Button { .. },
            ..
        } | Input::Sticks(_)
    ) {
        state.keyboard.record_input();
    }
    if matches!(
        input,
        Input::FocusedWindowClosed
            | Input::ControllerDisconnected
            | Input::Event {
                event: Event::Focus { .. },
                ..
            }
    ) {
        cancel_mapping(state);
    }
}

/// Advances routing by one input. Performs no I/O.
#[must_use]
pub fn step(mut state: State, input: Input) -> (State, Vec<Effect>) {
    if let Input::Event {
        event: Event::Button { name, state: button },
        elapsed,
    } = &input
        && state.settings.listening_pad().is_some()
    {
        state.passthrough_buttons.retain(|held| held != name);
        let mut effects = Vec::new();
        if let Some(save) = state.settings.listen_button(*name, *button, *elapsed) {
            effects.push(save);
            sync_controller(&mut state, &mut effects);
        }
        return (state, effects);
    }
    prepare_input(&mut state, &input);
    let had_adjuster = state.adjuster.is_some();
    let mut closed = Vec::new();
    if matches!(input, Input::FocusedWindowClosed) {
        state.pending_read = crate::adjuster::PendingRead::Idle;
        if let Some(mut gauge) = state.adjuster.take() {
            gauge.revert();
            closed.extend(adjuster_effect(&gauge, true));
        }
    }
    let (mut state, mut effects, mut gap) = match focus_gap(&mut state, input) {
        GapStep::Done(effects) => (state, effects, Vec::new()),
        GapStep::Route(input, gap) => {
            let (state, effects) = routed_step(state, *input);
            (state, effects, gap)
        }
    };
    if let Some(request) = state.core.confirmation.take() {
        ask_mapping(&mut state, request, &mut effects);
    }
    if matches!(state.focus_gap, FocusGap::Away(_)) && !pad_passed_through(&state) {
        gap.append(&mut leave_gap(&mut state));
    }
    effects.append(&mut closed);
    effects.append(&mut gap);
    if state
        .adjuster
        .as_ref()
        .is_some_and(crate::adjuster::Gauge::is_zoom)
        && state.core.focused_zoom().is_none()
    {
        state.adjuster = None;
    }
    if let Some(gauge) = &state.adjuster {
        state.core.bar.set_ticker(Some(crate::ticker::adjuster_entries(
            gauge,
            state.core.pad_family(),
            state.core.focused_zoom(),
        )));
    } else if had_adjuster {
        state.core.refresh_ticker();
    }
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
        state.core.set_pad_taken_back(false);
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
            released.extend(adjuster_effect(&gauge, true));
        }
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
    let ticks = matches!(input, Input::Tick { .. });
    let is_event = matches!(input, Input::Event { .. });
    let (mut state, mut routed) = step_input(state, input);
    let mut effects = released;
    effects.append(&mut routed);
    settle_ended(&mut state, &mut effects);
    release_on_open(&mut state, &mut effects);
    release_passthrough_overlays(&mut state, &mut effects);
    state.overlay_stack = open_overlays(&state);
    let (mut state, mut effects) = if (is_reply && state.frames.len() == depth) || state.frames.len() > depth
    {
        run(state, effects)
    } else {
        (state, effects)
    };
    if ticks || (is_event && state.frames.len() <= depth) {
        state.drain_admitted(&mut effects);
    }
    (state, effects)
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
        Input::Volume(value) => (volume_read(state, value), Vec::new()),
        Input::AudioMuted(muted) => {
            apply_mute(&mut state, muted);
            (state, Vec::new())
        }
        Input::MicrophoneMuted(muted) => {
            apply_microphone_mute(&mut state, muted);
            (state, Vec::new())
        }
        Input::AudioOutputs(result) => sound::output_choices(state, result),
        Input::AudioOutputSelected(result) => {
            apply_output_selected(&mut state, result);
            (state, Vec::new())
        }
        Input::Brightness(value) => (brightness_read(state, value), Vec::new()),
        Input::WindowSize(value) => (size_read(state, value), Vec::new()),
        Input::ChoiceList(slots) => {
            state.launcher = None;
            state.choice_list = Some(crate::choice_list::List::new(slots));
            (state, Vec::new())
        }
        Input::ReleaseInfo(info) => {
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
            state.sync_bar_update();
            (state, Vec::new())
        }
        Input::Choice(choice) => open_choice(state, *choice),
        input @ (Input::DisplayModes { .. }
        | Input::BarFont(_)
        | Input::BarCorner(_)
        | Input::UpdateChannel(_)
        | Input::ModalityLog(_)
        | Input::DisplayScale(_)
        | Input::Wallpapers { .. }
        | Input::WallpaperSaved(_)
        | Input::ModeApplied(_)
        | Input::ControllerBindings(_)
        | Input::PressedButtons(_)
        | Input::ControllerDeadzones(_)
        | Input::ControllerRecentres(_)
        | Input::ActiveController(_)
        | Input::Controllers(_)
        | Input::Microphones(_)
        | Input::RemoteHosts(_)
        | Input::SpeechRouting { .. }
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
    state.launcher = Some(launcher);
    let mut effects = Vec::new();
    release_pad(&mut state, Handoff::Open(Overlay::ChoiceList), &mut effects);
    (state, effects)
}

fn open_choice(mut state: State, choice: crate::choice::Choice) -> (State, Vec<Effect>) {
    state.audio_choice = None;
    state.capture_choice = None;
    state.mapping_choice = None;
    state.settings_choice = None;
    state.choice_buttons.clear();
    state.choice = Some(crate::choice::Open::new(choice));
    let mut effects = Vec::new();
    release_pad(&mut state, Handoff::Open(Overlay::ChoiceList), &mut effects);
    (state, effects)
}

fn ask_mapping(state: &mut State, request: crate::Confirmation, effects: &mut Vec<Effect>) {
    use crate::choice::{Choice, Entry, Timing};
    let label = request.label.trim_end_matches(['.', '!', '?']);
    let question = Choice::yes_no(format!("{label}?"), Entry::new("Yes"), Entry::new("No"))
        .with_timing(Timing::AfterRelease(Duration::from_secs(10)));
    let (next, opened) = open_choice(core::mem::take(state), question);
    *state = next;
    effects.extend(opened);
    if let Some(choice) = &mut state.choice {
        choice.opener_released();
    }
    state.choice_buttons.clone_from(&state.passthrough_buttons);
    state.mapping_choice = Some(request);
}

fn cancel_mapping(state: &mut State) {
    crate::plugin::cancel_confirmations(&mut state.core);
    if state.mapping_choice.take().is_some() {
        state.choice = None;
    }
}

fn mapping_answer(state: &mut State, effects: &mut Vec<Effect>) {
    if state.choice_open() {
        return;
    }
    if let Some(request) = state.mapping_choice.take()
        && let Some(choice) = state.choice.take()
        && choice.outcome() == crate::choice::Outcome::Picked(0)
    {
        let actions = state.core.track_actions(request.spoken, vec![request.action]);
        effects.extend(actions.into_iter().map(Effect::Apply));
    }
}

fn title_tasks(focus: Event) -> Vec<Task> {
    vec![Task::Supervise, Task::Route(focus), Task::ReadClock]
}

fn frame_input(state: State, input: Input) -> (State, Vec<Effect>) {
    let tasks = match input {
        Input::Tick { elapsed } => tick_tasks(elapsed).into(),
        Input::Event { event, elapsed } => event_tasks(event, elapsed),
        Input::FocusTitle { app_id, title } => title_tasks(Event::Focus { app_id, title }),
        Input::Speech(input) => vec![Task::Speech(input)],
        Input::PluginExited { plugin } => vec![Task::PluginExited(plugin)],
        Input::Menu(_)
        | Input::Launcher(_)
        | Input::CloseInvitation
        | Input::Adjusters(_)
        | Input::Volume(_)
        | Input::AudioMuted(_)
        | Input::MicrophoneMuted(_)
        | Input::AudioOutputs(_)
        | Input::AudioOutputSelected(_)
        | Input::Brightness(_)
        | Input::WindowSize(_)
        | Input::ChoiceList(_)
        | Input::Choice(_)
        | Input::DisplayModes { .. }
        | Input::Wallpapers { .. }
        | Input::WallpaperSaved(_)
        | Input::BarFont(_)
        | Input::BarCorner(_)
        | Input::UpdateChannel(_)
        | Input::ModalityLog(_)
        | Input::DisplayScale(_)
        | Input::ModeApplied(_)
        | Input::ControllerBindings(_)
        | Input::PressedButtons(_)
        | Input::ControllerDeadzones(_)
        | Input::ControllerRecentres(_)
        | Input::ActiveController(_)
        | Input::Controllers(_)
        | Input::Microphones(_)
        | Input::RemoteHosts(_)
        | Input::SpeechRouting { .. }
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
            if sticks.left != (0, 0) || sticks.right != (0, 0) {
                state.core.guide_preview = None;
            }
            state.choice_stick = sticks.right.1;
            adjuster_sticks(&mut state, *sticks, &mut effects);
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
        Input::ControllerDisconnected => {
            state.settings.stop_listening();
            disconnect_controller(&mut state, &mut effects);
            if state.speech.held {
                return run_tasks(state, vec![Task::Speech(SpeechInput::Disconnected)], effects);
            }
        }
        Input::FocusedWindowClosed
        | Input::Menu(_)
        | Input::Launcher(_)
        | Input::CloseInvitation
        | Input::Adjusters(_)
        | Input::Volume(_)
        | Input::AudioMuted(_)
        | Input::MicrophoneMuted(_)
        | Input::AudioOutputs(_)
        | Input::AudioOutputSelected(_)
        | Input::Brightness(_)
        | Input::WindowSize(_)
        | Input::ChoiceList(_)
        | Input::Choice(_)
        | Input::DisplayModes { .. }
        | Input::Wallpapers { .. }
        | Input::WallpaperSaved(_)
        | Input::BarFont(_)
        | Input::BarCorner(_)
        | Input::UpdateChannel(_)
        | Input::ModalityLog(_)
        | Input::DisplayScale(_)
        | Input::ModeApplied(_)
        | Input::ControllerBindings(_)
        | Input::PressedButtons(_)
        | Input::ControllerDeadzones(_)
        | Input::ControllerRecentres(_)
        | Input::ActiveController(_)
        | Input::Controllers(_)
        | Input::Microphones(_)
        | Input::RemoteHosts(_)
        | Input::SpeechRouting { .. }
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
    let transcript = tasks
        .iter()
        .find_map(|task| {
            if let Task::Controller(Event::Speech { text }) = task {
                Some(state.claim_transcript(text))
            } else {
                None
            }
        })
        .map_or_else(transcript::Held::default, transcript::Held::new);
    state.frames.push(Frame {
        tasks: tasks.into(),
        awaiting: None,
        guide_chord: None,
        transcript,
        before: open_overlays(&state),
        spoken: Vec::new(),
        ignored: false,
    });
    run(state, effects)
}

impl State {
    fn holds_transcript(&self) -> bool {
        self.frames.last().is_some_and(|frame| frame.transcript.is_held())
    }

    fn drain_admitted(&mut self, effects: &mut Vec<Effect>) {
        let secret = self.keyboard.password_field_active();
        for mut held in core::mem::take(&mut self.admitted) {
            if let Some(transcript) = held.take() {
                effects.push(transcript.settle(preview::SpeechOutcome::Unmatched { typed: false }, secret));
            }
        }
    }

    fn claim_transcript(&mut self, text: &tehuti_protocol::Text) -> transcript::Transcript {
        let found = self
            .admitted
            .iter()
            .position(|held| held.holds(text))
            .and_then(|index| self.admitted.remove(index).take());
        found.unwrap_or_else(|| {
            transcript::Transcript::new(None, text.clone(), self.keyboard.password_field_active())
        })
    }

    pub fn claim_for_resolver(&mut self, text: &tehuti_protocol::Text) {
        self.resolving = transcript::Held::new(self.claim_transcript(text));
    }

    pub fn resume_resolved_speech(&mut self, text: Option<&tehuti_protocol::Text>) {
        if let Some(mut transcript) = self.resolving.take() {
            if let Some(text) = text {
                transcript.reroute(text);
            }
            self.admitted.insert(0, transcript::Held::new(transcript));
        }
    }

    fn admit(&mut self, text: tehuti_protocol::Text) -> u64 {
        let number = self.next_transcript;
        self.next_transcript = self.next_transcript.saturating_add(1);
        let held = transcript::Transcript::new(Some(number), text, self.keyboard.password_field_active());
        self.admitted.push(transcript::Held::new(held));
        number
    }

    pub fn replace_core(&mut self, core: crate::State) -> Vec<Effect> {
        let secret = self.keyboard.password_field_active();
        let mut old = core::mem::replace(&mut self.core, core);
        old.take_pending_transcripts()
            .into_iter()
            .map(|held| held.settle(preview::SpeechOutcome::Unmatched { typed: false }, secret))
            .collect()
    }
}

fn settle_ended(state: &mut State, effects: &mut Vec<Effect>) {
    for mut ended in state.core.take_ended() {
        if let crate::plugin::Ending::Fell {
            launcher: Some(request),
            ..
        } = &ended.ending
        {
            effects.push(Effect::OpenLauncher(request.clone()));
        }
        let Some(held) = ended.transcript.take() else {
            continue;
        };
        let outcome = match ended.ending {
            crate::plugin::Ending::Took { plugin } => preview::SpeechOutcome::Plugin { plugin },
            crate::plugin::Ending::Fell { actions, launcher } => preview::fallback_outcome(
                state,
                held.text().as_str(),
                launcher
                    .map(Effect::OpenLauncher)
                    .into_iter()
                    .chain(actions.into_iter().map(Effect::Apply))
                    .collect(),
            ),
        };
        effects.push(held.settle(outcome, state.keyboard.password_field_active()));
    }
}

fn finish_frame(state: &State, mut frame: Frame, effects: &mut Vec<Effect>) {
    if let Some(held) = frame.transcript.take() {
        let outcome = preview::outcome(
            state,
            &frame.before,
            frame.ignored,
            held.text().as_str(),
            core::mem::take(&mut frame.spoken),
        );
        effects.push(held.settle(outcome, state.keyboard.password_field_active()));
    }
}

fn perform_speaking(state: &mut State, task: Task, effects: &mut Vec<Effect>) {
    let speaking = matches!(
        task,
        Task::Controller(Event::Speech { .. }) | Task::Route(Event::Speech { .. })
    );
    let depth = state.frames.len();
    let mark = effects.len();
    let holding = speaking && state.holds_transcript();
    perform(state, task, effects);
    if holding && let Some(added) = effects.get(mark..) {
        let added = added.to_vec();
        collect_spoken(state, depth, &added);
    }
}

fn collect_spoken(state: &mut State, depth: usize, added: &[Effect]) {
    if let Some(frame) = depth.checked_sub(1).and_then(|index| state.frames.get_mut(index))
        && frame.transcript.as_mut().is_some()
    {
        frame.spoken.extend(
            added
                .iter()
                .filter(|effect| !matches!(effect, Effect::QueryPlugin(_) | Effect::DispatchPlugin { .. }))
                .cloned(),
        );
    }
}

fn sync_controller(state: &mut State, effects: &mut Vec<Effect>) {
    let input = &state.settings.input;
    let active = input.active_controller.as_deref();
    let binding = active.and_then(|key| input.pad_settings(key).push_to_talk);
    let controls = input
        .controllers
        .iter()
        .find(|pad| Some(pad.key.as_str()) == active)
        .and_then(|pad| pad.controls.as_ref());
    state.core.set_controller_push_to_talk(binding);
    state.core.pressed_talk = active.and_then(|key| input.pressed_buttons.get(key).copied());
    if let Some(controls) = controls {
        state.core.set_pad_family(controls.family);
        state.core.controller_buttons = Some(controls.buttons.clone());
    } else {
        state.core.controller_buttons = None;
    }
    effects.extend(state.core.talk_notice().map(Effect::Apply));
}

fn connected_controllers(state: &mut State, controllers: Vec<ControllerInfo>, effects: &mut Vec<Effect>) {
    state.settings.configure_controllers(controllers);
    let input = &mut state.settings.input;
    let mut enabled = input
        .controllers
        .iter()
        .filter(|pad| input.controller_enabled(&pad.key));
    let active = enabled
        .clone()
        .find(|pad| input.controller_in_use(&pad.key))
        .or_else(|| enabled.find(|pad| pad.controls.is_some()));
    input.active_controller = active.map(|pad| pad.key.clone());
    sync_controller(state, effects);
}

#[expect(
    clippy::too_many_lines,
    reason = "one exhaustive match over every input, handling settings variants"
)]
fn settings_input(mut state: State, input: Input) -> (State, Vec<Effect>) {
    let mut effects = Vec::new();
    match input {
        Input::DisplayModes { modes, current } => state.settings.configure(modes, current),
        Input::BarFont(font) => state.settings.bar_font = font,
        Input::BarCorner(corner) => state.settings.bar_corner = corner,
        Input::UpdateChannel(channel) => state.settings.updates.channel = channel,
        Input::ModalityLog(enabled) => state.settings.modality_log = enabled,
        Input::DisplayScale(scale) => state.settings.scale = scale,
        Input::Wallpapers {
            names,
            locked,
            current,
        } => state.settings.configure_wallpapers(names, locked, current),
        Input::WallpaperSaved(index) => state.settings.wallpaper_saved(index),
        Input::ModeApplied(current) => state.settings.applied(current, &mut effects),
        Input::PressedButtons(bindings) => {
            state.settings.input.pressed_buttons = bindings;
            sync_controller(&mut state, &mut effects);
        }
        Input::ControllerBindings(bindings) => {
            state.settings.input.restore_bindings(&bindings);
            sync_controller(&mut state, &mut effects);
        }
        Input::ControllerDeadzones(deadzones) => state.settings.input.controller_deadzones = deadzones,
        Input::ControllerRecentres(rests) => state.settings.input.controller_recentres = rests,
        Input::ActiveController(name) => {
            state.settings.input.active_controller = Some(name);
            sync_controller(&mut state, &mut effects);
        }
        Input::Controllers(pads) => {
            let lost = state
                .take_pad
                .as_ref()
                .is_some_and(|key| !pads.iter().any(|pad| pad.key == *key));
            connected_controllers(&mut state, pads, &mut effects);
            if lost {
                state.passthrough_ptt = false;
                return run_tasks(state, vec![Task::Speech(SpeechInput::Disconnected)], effects);
            }
        }
        Input::Microphones(microphones) => state.settings.configure_microphones(microphones),
        Input::RemoteHosts(hosts) => state.settings.configure_remote_hosts(hosts),
        Input::SpeechRouting {
            location,
            remote_languages,
        } => state
            .settings
            .configure_speech_routing(location, remote_languages),
        Input::InputChoices {
            controller,
            microphone,
            speech_engine,
            disabled_controllers: off_pads,
            disabled_microphones,
        } => state.settings.restore_input(
            controller,
            microphone,
            speech_engine,
            &off_pads,
            disabled_microphones,
        ),
        Input::Menu(_)
        | Input::Launcher(_)
        | Input::CloseInvitation
        | Input::Adjusters(_)
        | Input::Volume(_)
        | Input::AudioMuted(_)
        | Input::MicrophoneMuted(_)
        | Input::AudioOutputs(_)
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
    let mut effects = Vec::new();
    emit_actions(&mut state.quick_info, actions, Effect::PluginAction, &mut effects);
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
    state.command_overlay_buttons.clear();
    state.update.controller_disconnected();
    state.sync_bar_update();
    state.quick_info.clear_buttons();
    state.core.controller_disconnected();
}

fn update_sticks(state: &mut State, sticks: Sticks) {
    if !state.choice_list_open() && !state.core.passthrough() && state.core.menu().is_none() {
        state.keyboard.left_stick(sticks.left.0, sticks.left.1);
        state.mouse.sticks = sticks;
    }
}

fn apply_text_field(
    state: &mut State,
    active: bool,
    changed: bool,
    kind: crate::keyboard::FieldKind,
) -> bool {
    update_text_field(state, active, changed, kind);
    state.core.set_dictation_field(active, kind);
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
        Overlay::Adjuster => {
            if state.pending_read.is_pending() {
                state.pending_read = crate::adjuster::PendingRead::Idle;
            }
            if let Some(mut gauge) = state.adjuster.take() {
                gauge.revert();
                effects.extend(adjuster_effect(&gauge, true));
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
        Overlay::Settings => state.settings.release_buttons(),
        Overlay::Mouse => release_pointer(state, handoff, effects),
        Overlay::Application => release_held_keys(state, effects),
        Overlay::Cursor
        | Overlay::Bar
        | Overlay::UpdateConfirmation
        | Overlay::ChoiceList
        | Overlay::SystemMenu
        | Overlay::CommandOverlay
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
            state.audio_choice = None;
            state.settings.close(effects);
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
        state.tool_pad = ToolPad::Idle;
        release_pad(state, Handoff::Passthrough, effects);
    }
}

fn open_overlays(state: &State) -> Vec<Overlay> {
    STACK
        .into_iter()
        .filter(|layer| match layer {
            Overlay::UpdateConfirmation => state.update.confirmation().is_some(),
            Overlay::Adjuster => state.adjuster.is_some() || state.pending_read.is_pending(),
            Overlay::Settings => state.settings.open,
            Overlay::ChoiceList => state.choice_list_open(),
            Overlay::SystemMenu => state.core.menu().is_some(),
            Overlay::CommandOverlay => state.command_overlay.is_some(),
            Overlay::Secret => state.secret_prompt == SecretPrompt::Visible,
            Overlay::Keyboard => state.keyboard.is_open(),
            Overlay::Mouse => state.mouse.active(),
            Overlay::Bar
            | Overlay::Cursor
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
    let depth = state.frames.len();
    let mark = effects.len();
    let holding = state.holds_transcript();
    resume_frame(state, reply, effects);
    if holding && let Some(added) = effects.get(mark..) {
        let added = added.to_vec();
        collect_spoken(state, depth, &added);
    }
}

fn resume_frame(state: &mut State, reply: Input, effects: &mut Vec<Effect>) {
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
            if let Some(aborted) = state.frames.pop() {
                finish_frame(state, aborted, effects);
            }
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
pub(crate) fn unmapped_new_request(
    core: &crate::State,
    event: &Event,
) -> Option<crate::unit_verbs::LauncherRequest> {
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

fn routed_note(
    core: &crate::State,
    text: &str,
    first: Option<Action>,
    resolved_match: Option<(String, Action)>,
) -> transcript::Routed {
    let clipboard = crate::clipboard::ClipboardVerb::parse(text).is_some();
    let fuzzy = (!clipboard)
        .then(|| {
            core.fuzzy_speech_match(text)
                .filter(|matched| first.as_ref() == Some(&matched.action))
        })
        .flatten();
    let matched = (!clipboard)
        .then(|| {
            resolved_match
                .filter(|(_, action)| first.as_ref() == Some(action))
                .map(|(verb, _)| verb)
        })
        .flatten();
    transcript::Routed {
        matched,
        first,
        fuzzy,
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
    if route
        && request.is_none()
        && let Some(creation) = unmapped_new_request(&state.core, &event)
    {
        effects.push(Effect::OpenLauncher(creation));
        return;
    }
    let resolved_match = if let Event::Speech { text } = &event {
        crate::mapped_speech_match(
            crate::focused_context(&state.core),
            crate::global_context(&state.core),
            text.as_str(),
        )
    } else {
        None
    };
    let core_state = &mut state.core;
    let mut requested = None;
    if route {
        let (next, mut routed) = match request {
            Some((key, permissions)) => {
                requested = Some(key);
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
        let routed = routed_note(
            &state.core,
            text.as_str(),
            actions.first().cloned(),
            resolved_match,
        );
        if let Some(frame) = state.frames.last_mut()
            && let Some(transcript) = frame.transcript.as_mut()
        {
            transcript.note(routed);
        }
        if let Some(key) = requested
            && let Some(frame) = state.frames.last_mut()
        {
            state.core.hold_transcript(&key, &mut frame.transcript);
        }
    }
    emit_actions(&mut state.quick_info, actions, Effect::Apply, effects);
}

fn emit_actions(
    quick_info: &mut crate::quick_info::QuickInfo,
    actions: Vec<Action>,
    apply: fn(Action) -> Effect,
    effects: &mut Vec<Effect>,
) {
    for action in actions {
        if action == Action::CycleInfo {
            let item = quick_info.cycle();
            effects.push(Effect::ShowInfo(item));
        } else {
            effects.push(apply(action));
        }
    }
}

/// Runs the top frame until it emits effects, waits for a reply or empties.
fn run(mut state: State, mut effects: Vec<Effect>) -> (State, Vec<Effect>) {
    loop {
        settle_ended(&mut state, &mut effects);
        let Some(frame) = state.frames.last_mut() else {
            return (state, effects);
        };
        if let Some((_, ran)) = &mut frame.guide_chord {
            *ran |= effects.iter().any(|effect| {
                matches!(
                    effect,
                    Effect::Apply(_)
                        | Effect::ShowInfo(_)
                        | Effect::RunMenuCommand(_)
                        | Effect::Chord(_)
                        | Effect::Click { .. }
                        | Effect::SpeechCommand(SpeechEffect::Start { .. })
                )
            });
        }
        if frame.awaiting.is_some() || (!effects.is_empty() && !frame.tasks.is_empty()) {
            return (state, effects);
        }
        let Some(task) = frame.tasks.pop_front() else {
            if let Some((button, ran)) = frame.guide_chord {
                effects.push(Effect::GuideChord { button, ran });
            }
            if let Some(done) = state.frames.pop() {
                finish_frame(&state, done, &mut effects);
            }
            return (state, effects);
        };
        perform_speaking(&mut state, task, &mut effects);
        release_on_open(&mut state, &mut effects);
        state.settle_test(&mut effects);
    }
}

fn perform(state: &mut State, task: Task, effects: &mut Vec<Effect>) {
    if let Task::Route(Event::Tick { elapsed }) = &task {
        advance_take(state, *elapsed);
        state.advance_sample(*elapsed);
    }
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
            let (next, actions, _) = crate::plugin::step(
                core::mem::take(&mut state.core),
                crate::plugin::Input::Exited { plugin },
            );
            state.core = next;
            emit_actions(&mut state.quick_info, actions, Effect::PluginAction, effects);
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
    {
        if gauge.is_zoom() {
            let zoom = state.core.focused_zoom();
            for action in gauge.tick_zoom(*elapsed, zoom) {
                effects.push(Effect::ZoomRepeat(action));
            }
        } else if gauge.tick(*elapsed) {
            effects.extend(adjuster_effect(gauge, false));
        }
    }
    if state
        .adjuster
        .as_ref()
        .is_some_and(crate::adjuster::Gauge::expired)
    {
        if let Some(gauge) = &state.adjuster {
            effects.extend(adjuster_effect(gauge, true));
        }
        remember_adjuster(state);
        state.adjuster = None;
    }
    true
}

fn capture_event(state: &State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let Event::Speech { text } = event else {
        return false;
    };
    let Some(command) = crate::menu::capture_command(text.as_str()) else {
        return false;
    };
    let picture = matches!(
        command,
        crate::menu::Command::Screenshot | crate::menu::Command::ScreenshotWindow
    );
    if picture && state.keyboard.is_open() {
        return false;
    }
    effects.push(Effect::RunMenuCommand(command));
    true
}

fn open_capture_choice(state: &mut State, effects: &mut Vec<Effect>) {
    let commands = crate::menu::CAPTURE_CHOICES.map(|command| {
        if command == crate::menu::Command::ToggleRecording {
            state.recording.command()
        } else {
            command
        }
    });
    let entries = commands
        .iter()
        .map(|command| crate::choice::Entry::new(command.label()))
        .collect();
    let choice = crate::choice::Choice::new("CAPTURE", entries).named();
    let (next, opened) = open_choice(core::mem::take(state), choice);
    *state = next;
    state.capture_choice = Some(commands);
    effects.extend(opened);
}

fn capture_answer(state: &mut State, effects: &mut Vec<Effect>) {
    let Some(commands) = state.capture_choice else {
        return;
    };
    match state.choice.as_ref().map(crate::choice::Open::outcome) {
        Some(crate::choice::Outcome::Picked(index)) => {
            state.capture_choice = None;
            if let Some(command) = commands.get(index) {
                effects.push(Effect::RunMenuCommand(*command));
            }
        }
        Some(crate::choice::Outcome::Cancelled | crate::choice::Outcome::Expired) | None => {
            state.capture_choice = None;
        }
        Some(crate::choice::Outcome::Pending) => {}
    }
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
        mapping_answer(state, effects);
    }
    if let Event::Speech { text } = &event
        && !state.keyboard.is_open()
        && !state.keyboard.password_field_active()
        && let Some(name) = crate::phrases::saved_destination_name(text.as_str())
    {
        effects.push(Effect::SaveDestination {
            name: name.to_owned(),
        });
        return;
    }
    if launcher_event(state, &event, effects) {
        return;
    }
    if let Event::Speech { text } = &event
        && let Some(route) =
            crate::unit_verbs::settings_route(text.as_str(), state.core.focused_app_id.as_deref())
    {
        match route {
            crate::unit_verbs::SettingsRoute::Microphone => state.settings.open_microphone(effects),
            crate::unit_verbs::SettingsRoute::CurrentContext { app_id } => {
                effects.push(Effect::ConfigureCurrentContext { app_id });
            }
        }
        return;
    }
    if let Event::Speech { text } = &event
        && let Some(request) = state.launcher_request(text.as_str())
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
            state.core.set_pad_taken_back(!state.core.pad_taken_back);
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
        && state.mapping_choice.is_none()
        && state.choice_list.as_ref().is_none_or(|list| !list.is_open())
    {
        if state.keyboard.tick(elapsed) {
            state.take = Take::AfterOwnHold;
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
        emit_actions(quick_info, actions, Effect::Apply, effects);
    }
    let mapped = [
        core.maps_stick(tehuti_protocol::Stick::Left),
        core.maps_stick(tehuti_protocol::Stick::Right),
    ];
    mouse.tick(elapsed, !keyboard_open, mapped, effects)
}

fn toggle_settings_phrase(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let Event::Speech { text } = event else {
        return false;
    };
    if !crate::phrases::is_settings_phrase(text.as_str()) {
        return false;
    }
    effects.extend(state.set_settings_open(!state.settings.open));
    true
}

fn settings_event(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    if toggle_settings_phrase(state, event, effects) {
        return true;
    }
    let start = effects.len();
    let handled = state.settings.event(event, effects);
    if state.settings.test_speech.is_some() {
        state.end_live_take();
    }
    if core::mem::take(&mut state.settings.updates.install_requested) {
        update_request_notice(state.update.request_update(true), "NO UPDATE AVAILABLE", effects);
        state.sync_bar_update();
    }
    if core::mem::take(&mut state.settings.updates.restart_requested) {
        state.settings.close(effects);
        state.settings.release_buttons();
        let choice = crate::choice::Choice::yes_no(
            "RESTART INTO UPDATE?",
            crate::choice::Entry::new("RESTART"),
            crate::choice::Entry::new("CANCEL"),
        );
        let (next, opened) = open_choice(core::mem::take(state), choice);
        *state = next;
        state.settings_choice = Some(SettingsChoice::Restart);
        state
            .choice_buttons
            .push(state.core.pad_family().button(crate::pad::Role::Confirm));
        effects.extend(opened);
    }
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
            return true;
        }
        if let Some(command) = crate::menu_input(&mut state.core, event) {
            if command == crate::menu::Command::Settings {
                if state.core.passthrough() {
                    state.tool_pad = ToolPad::Held;
                }
                state.settings.open = true;
                state.settings.page = Page::Categories;
            } else if command == crate::menu::Command::WhatCanISay {
                open_command_overlay(state);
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
        state.command_overlay = None;
        state.update.cancel();
        state.sync_bar_update();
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
    if let Event::Button {
        name,
        state: ButtonState::Released,
    } = event
    {
        let quick_info = state.quick_info.release_button(*name);
        let is_held = state.choice_buttons.contains(name)
            || state.adjuster_buttons.contains(name)
            || state.command_overlay_buttons.contains(name);
        if is_held || quick_info {
            if state.adjuster_buttons.contains(name)
                && let Some(gauge) = &mut state.adjuster
            {
                gauge.release_button(*name);
            }
            state.adjuster_buttons.retain(|held| held != name);
            if state.choice_buttons.contains(name) && state.core.sticks.holds(*name) {
                let _tap = state.core.sticks.release_modifier(*name);
                state.core.refresh_ticker();
            }
            state.choice_buttons.retain(|held| held != name);
            state.command_overlay_buttons.retain(|held| held != name);
            if let Some(actions) = crate::escape_chord(&mut state.core, event) {
                effects.extend(actions.into_iter().map(Effect::Apply));
            }
            return true;
        }
    }
    sync_keyboard_config(state);
    let dictation = state.keyboard.is_open() && matches!(event, Event::Speech { .. });
    if adjuster_phrase(state, event, dictation, effects)
        || sound_phrase(state, event, dictation, effects)
        || desktop_phrase(state, event, dictation, effects)
        || command_overlay_phrase(state, event, dictation)
        || default_phrase(state, event, dictation, effects)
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

fn open_command_overlay(state: &mut State) {
    let overlay = crate::command_overlay::CommandOverlay::open(
        state.core.command_overlay_groups(),
        state.core.pad_family(),
    );
    state.command_overlay = Some(overlay.selection());
}

fn command_overlay_phrase(state: &mut State, event: &Event, dictation: bool) -> bool {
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
    if !crate::command_overlay::is_open_phrase(text.as_str()) {
        return false;
    }
    open_command_overlay(state);
    state.core.keyboard_feedback(crate::command_overlay::VOICE_PHRASE);
    true
}

fn command_overlay_input(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let Some(mut overlay) = state.command_overlay() else {
        return false;
    };
    let Event::Button { name, state: button } = event else {
        return false;
    };
    if *button == ButtonState::Pressed && !state.command_overlay_buttons.contains(name) {
        state.command_overlay_buttons.push(*name);
    }
    match overlay.button(*name, *button) {
        crate::command_overlay::Response::Ignored => false,
        crate::command_overlay::Response::Moved => {
            state.command_overlay = Some(overlay.selection());
            true
        }
        crate::command_overlay::Response::Closed => {
            state.command_overlay = None;
            true
        }
        crate::command_overlay::Response::Run(action) => {
            state.command_overlay = None;
            run_command_overlay_action(state, event, action, effects);
            true
        }
    }
}

fn run_command_overlay_action(
    state: &mut State,
    event: &Event,
    action: crate::command_overlay::EntryAction,
    effects: &mut Vec<Effect>,
) {
    use crate::command_overlay::EntryAction;
    if state.core.passthrough() && matches!(action, EntryAction::OpenKeyboard | EntryAction::ToggleMouseMode)
    {
        state.tool_pad = ToolPad::Held;
    }
    match action {
        EntryAction::Confirm { action, label } => {
            state.core.confirmation = Some(crate::Confirmation {
                action,
                label,
                spoken: false,
            });
        }
        EntryAction::Protocol(action) => {
            let actions = state.core.track_dictation(event, vec![action]);
            emit_actions(&mut state.quick_info, actions, Effect::Apply, effects);
        }
        EntryAction::OpenKeyboard => {
            state.keyboard.open();
            state.core.keyboard_feedback("Keyboard");
        }
        EntryAction::ToggleMouseMode => state.mouse.toggle(effects),
        EntryAction::ShowInfo(item) => {
            let shown = state.quick_info.show(item);
            state.core.keyboard_feedback(shown.voice_name());
            effects.push(Effect::ShowInfo(shown));
        }
        EntryAction::Playback(goal) => {
            state.core.keyboard_feedback(goal.entry().primary);
            effects.push(Effect::Playback(goal));
        }
        EntryAction::SetMute(muted) => effects.push(Effect::SetMute(muted)),
        EntryAction::SetMicrophoneMute(muted) => effects.push(Effect::SetMicrophoneMute(muted)),
        EntryAction::ToggleMute => effects.push(Effect::ToggleMute),
        EntryAction::ToggleMicrophoneMute => effects.push(Effect::ToggleMicrophoneMute),
        EntryAction::ConfigureCurrentContext => effects.push(Effect::ConfigureCurrentContext {
            app_id: state.core.focused_app_id.clone(),
        }),
        EntryAction::OpenSettings => {
            state.settings.open = true;
            state.settings.page = Page::Categories;
        }
        EntryAction::Desktop(action) => {
            if matches!(
                action,
                crate::desktop::DesktopAction::Show | crate::desktop::DesktopAction::Toggle
            ) && pad_passed_through(state)
            {
                state.focus_gap = FocusGap::Leaving;
            }
            effects.push(Effect::Desktop(action));
        }
        EntryAction::Clipboard(verb) => {
            let actions = state.core.clipboard_actions(verb);
            let actions = state.core.track_dictation(event, actions);
            emit_actions(&mut state.quick_info, actions, Effect::Apply, effects);
        }
        EntryAction::None => {}
    }
}

fn desktop_phrase(state: &mut State, event: &Event, dictation: bool, effects: &mut Vec<Effect>) -> bool {
    let Event::Speech { text } = event else {
        return false;
    };
    let Some(action) = crate::desktop::DesktopAction::parse(text.as_str()) else {
        return false;
    };
    if dictation
        || state.keyboard.password_field_active()
        || state.settings.open
        || state.choice_open()
        || state
            .choice_list
            .as_ref()
            .is_some_and(crate::choice_list::List::is_open)
        || state.core.menu().is_some()
    {
        return false;
    }
    state.launcher = None;
    state.command_overlay = None;
    if matches!(
        action,
        crate::desktop::DesktopAction::Show | crate::desktop::DesktopAction::Toggle
    ) && pad_passed_through(state)
    {
        state.focus_gap = FocusGap::Leaving;
    }
    effects.push(Effect::Desktop(action));
    true
}

fn default_phrase(state: &mut State, event: &Event, dictation: bool, effects: &mut Vec<Effect>) -> bool {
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
    let Some(action) = crate::default_speech(&state.core, text.as_str()) else {
        return false;
    };
    run_command_overlay_action(state, event, action, effects);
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
        Overlay::UpdateConfirmation => update_confirmation_input(state, event, effects),
        Overlay::ChoiceList => {
            if state.choice_open() {
                choice_input(state, event, effects)
            } else if state
                .launcher
                .as_ref()
                .is_some_and(|launcher| launcher.list().is_open())
            {
                !matches!(event, Event::Tick { .. }) && launcher_event(state, event, effects)
            } else {
                choice_list_input(state, event)
            }
        }
        Overlay::Adjuster => {
            adjuster_input(state, event, effects)
                && (!matches!(event, Event::Speech { .. }) || ignore_speech(state))
        }
        Overlay::Settings => settings_input_layer(state, event, dictation, effects),
        Overlay::SystemMenu => {
            let mark = effects.len();
            let handled = !dictation && system_menu(state, event, effects);
            handled
                && (!matches!(event, Event::Speech { .. }) || effects.len() != mark || ignore_speech(state))
        }
        Overlay::CommandOverlay => command_overlay_input(state, event, effects),
        Overlay::Secret => secret_input(state, event),
        Overlay::Notice => quick_info_input(state, event, effects),
        Overlay::Keyboard => keyboard(state, event, effects),
        Overlay::Mouse => mouse_event(state, event, effects),
        Overlay::Application
        | Overlay::Bar
        | Overlay::Cursor
        | Overlay::SecretUnavailable
        | Overlay::MouseNotice => false,
    }
}

fn update_phrase(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    use crate::update::{Phrase, parse_phrase};
    let Event::Speech { text } = event else {
        return false;
    };
    let Some(phrase) = parse_phrase(text.as_str()) else {
        return false;
    };
    if phrase == Phrase::Update && state.core.context_maps_speech(text.as_str()) {
        return false;
    }
    state.open_updates(phrase, effects);
    true
}

fn update_request_notice(
    outcome: crate::update::RequestOutcome,
    unavailable: &str,
    effects: &mut Vec<Effect>,
) {
    use crate::update::RequestOutcome;
    match outcome {
        RequestOutcome::Prompted => {}
        RequestOutcome::Unavailable => effects.push(Effect::UpdateNotice(unavailable.into())),
        RequestOutcome::AlreadyRunning => effects.push(Effect::UpdateNotice("UPDATE ALREADY RUNNING".into())),
    }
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
        Event::Speech { .. } => ignore_speech(state),
        Event::Focus { .. } | Event::Tick { .. } => false,
    }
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
            let request =
                state
                    .launcher_request(text.as_str())
                    .unwrap_or_else(|| crate::unit_verbs::LauncherRequest {
                        kind: crate::unit_verbs::DestinationKind::Application,
                        query: text.as_str().into(),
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

fn choice_input(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let family = state.core.pad_family();
    let Some(choice) = state.choice.as_mut() else {
        return false;
    };
    match event {
        Event::Button { name, state: button } => {
            if *name == ButtonName::Start || state.core.push_to_talk(*name) {
                return false;
            }
            if *button == ButtonState::Pressed && !state.choice_buttons.contains(name) {
                state.choice_buttons.push(*name);
                if !matches!(state.audio_choice, Some(sound::OutputChoice::Applying)) {
                    let before = state.audio_choice.as_ref().map(|_| choice.clone());
                    choice.press(*name, family);
                    sound::output_answer(state, before, effects);
                    capture_answer(state, effects);
                    settings_answer(state, effects);
                    mapping_answer(state, effects);
                }
            }
            true
        }
        Event::Speech { .. } => ignore_speech(state),
        Event::Focus { .. } | Event::Tick { .. } => false,
    }
}

fn settings_answer(state: &mut State, effects: &mut Vec<Effect>) {
    if state.settings_choice == Some(SettingsChoice::Restart)
        && let Some(choice) = state.choice.as_ref()
        && choice.outcome() != crate::choice::Outcome::Pending
    {
        state.settings_choice = None;
        if choice.outcome() == crate::choice::Outcome::Picked(0) && state.settings.updates.restart_ready {
            effects.push(Effect::RestartIntoUpdate);
        } else {
            state.settings.release_buttons();
            state.settings.open_updates(UpdatesRow::Restart, effects);
        }
    }
}

fn ignore_speech(state: &mut State) -> bool {
    if let Some(frame) = state.frames.last_mut() {
        frame.ignored = true;
    }
    true
}

fn choice_list_input(state: &mut State, event: &Event) -> bool {
    let Event::Button { name, state: button } = event else {
        return state.choice_list_open() && matches!(event, Event::Speech { .. }) && ignore_speech(state);
    };
    if !state.choice_list_open() {
        return false;
    }
    if *button == ButtonState::Pressed && !state.choice_buttons.contains(name) {
        state.choice_buttons.push(*name);
        let family = state.core.pad_family();
        if let Some(list) = &mut state.choice_list {
            if *name == family.button(crate::pad::Role::Back) {
                list.cancel();
            } else if *name == family.button(crate::pad::Role::Confirm) || *name == ButtonName::Start {
                list.confirm();
            } else if *name == ButtonName::DpadUp {
                list.move_selection(false);
            } else if *name == ButtonName::DpadDown {
                list.move_selection(true);
            }
        }
    }
    true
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

fn lower_view_owns_pad(state: &State) -> bool {
    state.choice_list_open() || state.settings.open || state.keyboard.is_open() || state.mouse.active()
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
    if dictation
        || state.core.menu().is_some()
        || matches!(event, Event::Button { name, .. } if state.core.pressed_talk == Some(*name))
    {
        return false;
    }
    settings_event(state, event, effects)
}

fn password_suppresses(state: &State, event: &Event) -> bool {
    state.keyboard.password_field_active()
        && (matches!(event, Event::Button { name, .. }
            if state.core.push_to_talk(*name)
                || (*name == ButtonName::Record && state.core.record_override_active()))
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
    if crate::menu_button_release(&mut state.core, &event) || system_menu(state, &event, effects) {
        return;
    }
    if state.keyboard.password_field_active() && matches!(event, Event::Speech { .. }) {
        effects.push(Effect::PasswordSpeechIgnored);
        return;
    }
    if !state.choice_list_open()
        && !state.keyboard.is_open()
        && toggle_settings_phrase(state, &event, effects)
    {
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
    if state.test_event(&event, effects) {
        return;
    }
    if let Event::Button {
        name,
        state: ButtonState::Pressed,
    } = event
        && name != ButtonName::Guide
        && state.core.guide_held()
        && let Some(frame) = state.frames.last_mut()
    {
        frame.guide_chord = Some((name, false));
    }
    state.core.record.suspended = state.overlay_owns_pad()
        || state.keyboard.is_open()
        || state.mouse.active()
        || state.settings.open
        || state.choice_list_open()
        || state.choice.is_some()
        || state.launcher.is_some();
    if let Event::Button { name, state: button } = &event
        && let Some(index) = state.record_presses.iter().position(|(held, _)| held == name)
    {
        if *button == ButtonState::Released {
            state.passthrough_buttons.retain(|held| held != name);
            let (_, owner) = state.record_presses.remove(index);
            match owner {
                RecordPress::Talk(chord)
                    if chord.iter().all(|member| {
                        *member == *name || state.record_presses.iter().any(|(held, _)| held == member)
                    }) =>
                {
                    speech(state, SpeechInput::Release, effects);
                }
                RecordPress::Action => {
                    drop(state.core.record_action_input(&event));
                }
                RecordPress::Talk(_) | RecordPress::Ignored => {}
            }
        }
        return;
    }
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
        state.take = Take::AfterOwnHold;
        frame.tasks.push_front(Task::Speech(SpeechInput::Release));
        frame.tasks.push_front(Task::Speech(SpeechInput::Press));
    }
}

fn system_voice_request(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    if !state.keyboard.password_field_active()
        && !state.test_blocked()
        && let Event::Speech { text } = event
        && crate::phrases::TEST_SPEECH.matches_sentence(text.as_str(), crate::dictation::FINAL_PUNCTUATION)
    {
        state.settings.close(effects);
        state.settings.open_test_speech(false);
        state.end_live_take();
        return true;
    }
    !password_suppresses(state, event)
        && (capture_event(state, event, effects)
            || (!state.keyboard.is_open() && update_phrase(state, event, effects)))
}

fn record_press(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let Event::Button {
        name,
        state: ButtonState::Pressed,
    } = event
    else {
        return false;
    };
    if state.overlay_owns_pad()
        || state.core.level() != crate::Level::App
        || state.core.passthrough_context()
        || state.keyboard.password_field_active()
        || state
            .core
            .chord_owner(*name, ButtonState::Pressed.into())
            .is_some()
    {
        return false;
    }
    let override_active = state.core.record_override_active();
    if *name != ButtonName::Record && !(app_talk_chord(state) && state.core.push_to_talk(*name)) {
        return false;
    }
    let owner = if *name == ButtonName::Record && override_active {
        let actions = state.core.record_action_input(event).unwrap_or_default();
        effects.extend(actions.into_iter().map(Effect::Apply));
        RecordPress::Action
    } else if state.core.push_to_talk(*name) {
        RecordPress::Talk(state.core.talk_buttons().0.to_vec())
    } else {
        RecordPress::Ignored
    };
    state.record_presses.push((*name, owner.clone()));
    if let RecordPress::Talk(chord) = owner
        && chord
            .iter()
            .all(|member| state.record_presses.iter().any(|(held, _)| held == member))
    {
        speech(state, SpeechInput::Press, effects);
    }
    true
}

fn app_talk_chord(state: &State) -> bool {
    let (chord, source) = state.core.talk_buttons();
    state.core.record_override_active()
        || (source == crate::ownership::TalkSource::Context && chord.len() > 1)
}

fn passthrough_phrase(state: &mut State, event: &Event, effects: &mut Vec<Effect>) -> bool {
    let dictation = state.keyboard.is_open() && matches!(event, Event::Speech { .. });
    adjuster_phrase(state, event, dictation, effects)
        || sound_phrase(state, event, dictation, effects)
        || desktop_phrase(state, event, dictation, effects)
        || command_overlay_phrase(state, event, dictation)
        || default_phrase(state, event, false, effects)
}

fn routed_controller(state: &mut State, event: Event, effects: &mut Vec<Effect>) {
    if matches!(event, Event::Speech { .. }) {
        cancel_mapping(state);
    }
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
    if state.core.passthrough() {
        if passthrough_phrase(state, &event, effects) {
            return;
        }
        if !state.overlay_owns_pad() {
            passthrough_controller(state, event, effects);
            return;
        }
    }
    if (app_talk_chord(state) && record_press(state, &event, effects))
        || reserved_input(state, &event, effects)
        || record_press(state, &event, effects)
    {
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

fn view_talks(state: &State) -> bool {
    state.core.talk_buttons().0 == [ButtonName::Select]
}

fn end_tap(state: &mut State, session: u64) {
    if view_talks(state) {
        state.take = Take::ViewTapped {
            session,
            since: Duration::ZERO,
        };
    } else {
        state.take = Take::Idle;
        push_too_short(state, session);
    }
}

fn push_too_short(state: &mut State, session: u64) {
    if let Some(frame) = state.frames.last_mut() {
        frame.tasks.push_front(Task::Speech(SpeechInput::Failed {
            session,
            reason: SpeechFailure::TooShort,
        }));
    }
}

fn advance_take(state: &mut State, elapsed: Duration) {
    match &mut state.take {
        Take::Idle | Take::AfterOwnHold => {}
        Take::Held(held) => *held = held.saturating_add(elapsed),
        Take::ViewTapped { session, since } => {
            *since = since.saturating_add(elapsed);
            if *since > SECOND_TAP_WINDOW {
                let session = *session;
                state.take = Take::Idle;
                push_too_short(state, session);
            }
        }
    }
}

fn begin_take(state: &mut State, first: Option<&SpeechEffect>, tapped: bool) {
    match first {
        Some(SpeechEffect::Start { .. }) if state.take != Take::AfterOwnHold => {
            state.take = Take::Held(Duration::ZERO);
        }
        Some(SpeechEffect::Stop { session, .. }) if tapped => end_tap(state, *session),
        _ => {}
    }
}

fn speech(state: &mut State, input: SpeechInput, effects: &mut Vec<Effect>) {
    if state.test_input(&input) {
        return;
    }
    let input = match (input, &state.take) {
        (SpeechInput::Press, Take::ViewTapped { .. }) => {
            state.take = Take::Idle;
            state.mouse.toggle(effects);
            return;
        }
        (SpeechInput::Release, Take::Held(held)) if *held < SHORTEST_TAKE => SpeechInput::Tap,
        (input, _) => input,
    };
    if matches!(
        input,
        SpeechInput::Release | SpeechInput::Cancel | SpeechInput::Disconnected | SpeechInput::Unavailable
    ) {
        state.take = Take::Idle;
    }
    let tapped = input == SpeechInput::Tap;
    let transcript = if let SpeechInput::Transcript { session, text } = &input {
        Some((*session, text.clone()))
    } else {
        None
    };
    let fresh_press = input == SpeechInput::Press && !state.speech.held;
    if fresh_press {
        state.take_pad.clone_from(&state.settings.input.active_controller);
    }
    let (next, speech) = state.core.capture(core::mem::take(&mut state.speech), input);
    if fresh_press && speech.is_empty() {
        effects.push(Effect::RetrySpeech);
    }
    state.speech = next;
    if !state.speech.held {
        state.take_pad = None;
    }
    begin_take(state, speech.first(), tapped);
    if let Some((session, text)) = transcript {
        let takes_words = state.settings.test_speech.is_none()
            && speech
                .iter()
                .any(|effect| matches!(effect, SpeechEffect::Speech { .. }));
        state.drain_admitted(effects);
        let number = takes_words.then(|| state.admit(text.clone()));
        effects.push(Effect::TranscriptReceived {
            session,
            text,
            admitted: !speech.is_empty(),
            number,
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
