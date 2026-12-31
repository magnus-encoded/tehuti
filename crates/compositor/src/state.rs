//! Smithay state and protocol handlers for one output and its tiling layout.

#[path = "bar_corner.rs"]
mod bar_corner;

#[path = "loop_stalls.rs"]
mod loop_stalls;

#[path = "media.rs"]
mod media;

#[path = "recording.rs"]
mod recording;

#[path = "closing.rs"]
mod closing;

#[path = "ctl_state.rs"]
mod control;

use crate::pending_sequence::{PendingSequence, PendingStep};
use std::time::Instant;

use crate::keyboard_layout::{
    CompiledLayout, ContextLayouts, EnvironmentLayout, resolve_layout, resolve_startup_layout,
};
use crate::layout_window::LayoutWindow;

use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    delegate_compositor, delegate_data_control, delegate_data_device, delegate_ext_data_control,
    delegate_fractional_scale, delegate_output, delegate_seat, delegate_shm, delegate_viewporter,
    delegate_xdg_decoration,
    desktop::{Space, Window},
    input::{
        Seat, SeatHandler, SeatState,
        keyboard::{FilterResult, KeyboardHandle, KeyboardTarget, Keycode, ModifiersState, xkb},
        pointer::CursorImageStatus,
    },
    output::Output,
    reexports::{
        wayland_protocols::{
            wp::primary_selection::zv1::server::{
                zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1,
                zwp_primary_selection_device_v1::{self, ZwpPrimarySelectionDeviceV1},
                zwp_primary_selection_source_v1::{self, ZwpPrimarySelectionSourceV1},
            },
            xdg::{
                decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
                shell::server::{
                    xdg_surface::{self, XdgSurface},
                    xdg_toplevel,
                    xdg_wm_base::XdgWmBase,
                },
            },
        },
        wayland_server::{
            Client, DisplayHandle,
            backend::{ClientData, ClientId, DisconnectReason, ObjectId},
            protocol::{wl_buffer::WlBuffer, wl_seat::WlSeat, wl_surface::WlSurface},
        },
    },
    utils::{SERIAL_COUNTER, Serial},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, get_parent, is_sync_subsurface,
        },
        fractional_scale::{FractionalScaleHandler, FractionalScaleManagerState, with_fractional_scale},
        output::{OutputHandler, OutputManagerState},
        selection::{
            SelectionHandler, SelectionSource, SelectionTarget,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
                set_data_device_focus,
            },
            ext_data_control,
            primary_selection::{
                PrimaryDeviceManagerGlobalData, PrimaryDeviceUserData, PrimarySelectionHandler,
                PrimarySelectionState, PrimarySourceUserData, clear_primary_selection, set_primary_focus,
            },
            wlr_data_control,
        },
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
            decoration::{XdgDecorationHandler, XdgDecorationState},
        },
        shm::{ShmHandler, ShmState},
        viewporter::ViewporterState,
    },
};
use tehuti_core::AppIdentity;
use tehuti_core::dispatch::{Effect as DispatchEffect, Input as DispatchInput};
use tehuti_protocol::{Action, Event, KeyName};

const fn dispatch_elapsed(input: &DispatchInput) -> core::time::Duration {
    match input {
        DispatchInput::Tick { elapsed }
        | DispatchInput::Event { elapsed, .. }
        | DispatchInput::ClockRead(elapsed) => *elapsed,
        DispatchInput::Menu(_)
        | DispatchInput::Volume(_)
        | DispatchInput::AudioMuted(_)
        | DispatchInput::MicrophoneMuted(_)
        | DispatchInput::AudioOutputs(_)
        | DispatchInput::AudioOutputSelected(_)
        | DispatchInput::Brightness(_)
        | DispatchInput::WindowSize(_)
        | DispatchInput::Adjusters(_)
        | DispatchInput::Launcher(_)
        | DispatchInput::CloseInvitation
        | DispatchInput::ChoiceList(_)
        | DispatchInput::Choice(_)
        | DispatchInput::FocusTitle { .. }
        | DispatchInput::DisplayModes { .. }
        | DispatchInput::BarFont(_)
        | DispatchInput::BarCorner(_)
        | DispatchInput::UpdateChannel(_)
        | DispatchInput::ModalityLog(_)
        | DispatchInput::DisplayScale(_)
        | DispatchInput::ModeApplied(_)
        | DispatchInput::ControllerBindings(_)
        | DispatchInput::PressedButtons(_)
        | DispatchInput::ControllerDeadzones(_)
        | DispatchInput::ControllerRecentres(_)
        | DispatchInput::ActiveController(_)
        | DispatchInput::Controllers(_)
        | DispatchInput::Microphones(_)
        | DispatchInput::RemoteHosts(_)
        | DispatchInput::SpeechRouting { .. }
        | DispatchInput::InputChoices { .. }
        | DispatchInput::Speech(_)
        | DispatchInput::PluginReply { .. }
        | DispatchInput::PluginHandled { .. }
        | DispatchInput::PluginExited { .. }
        | DispatchInput::TextField { .. }
        | DispatchInput::ControllerDisconnected
        | DispatchInput::FocusedWindowClosed
        | DispatchInput::SecretPrompt(_)
        | DispatchInput::Sticks(_)
        | DispatchInput::PluginActive(_)
        | DispatchInput::PluginRequest(_)
        | DispatchInput::Supervised(_)
        | DispatchInput::SecretConfirmation(_)
        | DispatchInput::SpeechSent(_)
        | DispatchInput::SpeechPolled(_)
        | DispatchInput::Wallpapers { .. }
        | DispatchInput::WallpaperSaved(_)
        | DispatchInput::ReleaseInfo(_)
        | DispatchInput::OfferRollback
        | DispatchInput::UpdateFinished(_)
        | DispatchInput::Resume => core::time::Duration::ZERO,
    }
}

/// XKB keycodes are evdev codes plus 8.
const XKB_KEYCODE_OFFSET: u32 = 8;

/// How long the warning about display holders shows before the session leaves.
const HANDOFF_WARNING_HOLD: core::time::Duration = core::time::Duration::from_secs(2);

/// An injected monotonic clock.
struct InjectedClock(std::rc::Rc<dyn Fn() -> Instant>);

impl core::fmt::Debug for InjectedClock {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("InjectedClock")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum DesktopView {
    #[default]
    Windows,
    Desktop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Restart {
    None,
    Session,
    IntoUpdate,
}

#[derive(Debug)]
enum SessionRestore {
    Ready,
    Running(Box<crate::session_restore::Placements<WlSurface>>),
    Finished,
}

#[derive(Debug)]
pub struct Compositor {
    pub start_time: Instant,
    pointer: smithay::input::pointer::PointerHandle<Self>,
    pointer_location: smithay::utils::Point<f64, smithay::utils::Logical>,
    mouse_mode: bool,
    pub space: Space<LayoutWindow>,
    pub output: Option<Output>,
    headless: Option<(std::path::PathBuf, bool)>,
    dispatch: tehuti_core::dispatch::State,
    menu_config: crate::system_menu::Config,
    display_holders: Option<(std::path::PathBuf, std::path::PathBuf)>,
    holders_cache: Vec<crate::drm_holders::Holder>,
    exit_hold: Option<(u8, Instant)>,
    failures: (std::sync::mpsc::Sender<String>, std::sync::mpsc::Receiver<String>),
    settings_display: crate::settings::Display,
    bar_font_store: Option<crate::display_mode_store::Store>,
    modality_log_store: Option<ModalityLogStore>,
    modality_log_otlp_dropped: Option<std::sync::Arc<core::sync::atomic::AtomicU64>>,
    /// The pad that drives Tehuti; previews before confirmation too.
    controller_names: Vec<String>,
    /// Pads the user turned off on the Input page.
    disabled_controllers: Vec<String>,
    /// Pads whose rest the user asked to measure; the event loop answers from the pad.
    recentre_requests: Vec<String>,
    corner: bar_corner::Readings,
    input_choices: Option<crate::input_choice_store::Store>,
    saved_update_channel: Option<tehuti_core::update::Channel>,
    volume: Option<crate::volume::Backend>,
    update_manager: Option<crate::update::Manager>,
    brightness: Option<crate::brightness::Backend>,
    brightness_connector: Option<String>,
    remote_host_listing: Option<std::sync::mpsc::Receiver<std::io::Result<Vec<String>>>>,
    microphone_listing:
        Option<std::sync::mpsc::Receiver<std::io::Result<Vec<tehuti_core::dispatch::Microphone>>>>,
    previous_tick: Instant,
    injected_clock: Option<InjectedClock>,
    driver_clock: crate::driver::Clock,
    driver_elapsed: core::time::Duration,
    pub(crate) control_inputs: std::collections::VecDeque<crate::ctl::Event>,
    pub(crate) control_sequence: u64,
    dim_elapsed: core::time::Duration,
    focus_outline_ids: [smithay::backend::renderer::element::Id; 4],
    step_mark_ids: [smithay::backend::renderer::element::Id; 4],
    popups: smithay::desktop::PopupManager,
    xdg_role_surfaces:
        std::collections::HashMap<smithay::reexports::wayland_server::backend::ObjectId, WlSurface>,
    new_role_surface: Option<WlSurface>,
    plugins: Option<crate::plugins::Plugins>,
    quit_requested: bool,
    session_restore: SessionRestore,
    session_exit_status: Option<u8>,
    restart: Restart,
    speech_process: Option<crate::speech::SpeechProcess>,
    testing: crate::speech::Testing,
    confirmation: crate::secret_confirmation::SecretConfirmation<WlSurface>,
    notice_until: Option<Instant>,
    taps: tehuti_core::tap_hold::TapHold<Keycode>,
    pending_sequence: PendingSequence,
    taps_on_wall_clock: bool,
    notice_text: Option<String>,
    info_notice: InfoNotice,
    quick_info: crate::quick_info::Source,
    media: Option<media::Media>,
    recording_failure: Option<String>,
    workspace_feedback: crate::workspace_feedback::Feedback,
    launcher: crate::launcher::Session,
    /// Each installed context with its file, so a broken edit keeps the last good version.
    context_files: Vec<(std::path::PathBuf, tehuti_protocol::Context)>,
    speech_context: Option<String>,
    speech_resolver: Option<crate::speech::resolver_worker::Link>,
    modality_log: Option<crate::modality_log::SessionRecorder>,
    speech_log_store: Option<SpeechLogStore>,
    speech_log: Option<crate::speech_log::SessionTakeLog>,
    speech_takes: Vec<(u64, SpeechTake)>,
    speech_stop: Option<SpeechStop>,
    held_buttons: Vec<tehuti_protocol::ButtonName>,
    closing: closing::Requests,
    closed_apps: Vec<(String, core::time::Duration)>,
    speech_title: String,
    warned_hotwords: crate::speech_vocabulary::OverCapWarned,
    launch_socket: Option<std::ffi::OsString>,
    placement: crate::window_placement::Placement<WlSurface, LayoutWindow>,
    desktop_view: DesktopView,
    surfaces: CompositorState,
    xdg_shell_state: XdgShellState,
    decoration_state: Option<XdgDecorationState>,
    shm_state: ShmState,
    _viewporter_state: ViewporterState,
    _fractional_scale_state: FractionalScaleManagerState,
    pub(crate) dmabuf: crate::rendering::DmabufSupport,
    recording: Option<recording::Session>,
    recording_runtime: Option<std::rc::Rc<dyn crate::recording_encoder::Runtime>>,
    timeline_level: crate::timeline_level::TimelineLevel,
    /// Last stick reading kept for the timeline at `info`.
    last_kept_sticks: Option<[i16; 4]>,
    /// Whether the last timeline input written was `CloseInvitation`.
    close_invitation_written: crate::timeline_level::CloseWritten,
    pub(crate) capture_source: crate::screenshot::CaptureSource,
    _output_manager_state: OutputManagerState,
    seat_state: SeatState<Self>,
    data_device_state: DataDeviceState,
    primary_selection_state: PrimarySelectionState,
    ext_data_control: ext_data_control::DataControlState,
    wlr_data_control: wlr_data_control::DataControlState,
    primary_selection_source: Option<ObjectId>,
    pending_primary_source: Option<ObjectId>,
    keyboard: KeyboardHandle<Self>,
    key_activity: loop_stalls::KeyActivity,
    window_focus: Option<(WlSurface, Option<String>)>,
    /// The window focus last left for no window, until a window takes focus.
    unfocused_window: Option<smithay::reexports::wayland_server::Weak<WlSurface>>,
    controller_session: tehuti_core::controller::State,
    seat: Seat<Self>,
    shortcut_keycodes: Vec<(Keycode, u32)>,
    text_keys: std::collections::HashMap<char, (Keycode, ModifiersState)>,
    dead_text_keys: std::collections::HashMap<char, (Keycode, ModifiersState)>,
    context_layouts: ContextLayouts,
    keymap: String,
    pub(crate) text_input: crate::text_input::TextInput,
    pub(crate) capture_sessions: crate::image_capture::Sessions,
    keyboard_reserved: i32,
    /// Keyboard focus moved while smithay held the keyboard lock; its dispatch runs once the lock is released (#445).
    focus_change_dispatch: Option<DispatchInput>,
    /// Keys a held pad button keeps down, with the keycode they went down on.
    held_pad_keys: Vec<(KeyName, Keycode)>,
    /// Host Meta keys currently down, as evdev codes; Meta is the Guide button.
    meta_held: Vec<u32>,
    /// Host keys a Meta chord consumed, so their release is consumed too.
    consumed_host_keys: Vec<Keycode>,
    overlay_host_keys: Vec<(Keycode, tehuti_protocol::ButtonName)>,
    virtual_pad_buttons: Vec<tehuti_protocol::ButtonName>,
    /// Buttons pressed with Guide held (Start for the escape chord); the stream sees neither their press nor their release.
    chord_buttons: Vec<tehuti_protocol::ButtonName>,
    virtual_pad_talk: Vec<tehuti_protocol::ButtonName>,
    display: DisplayHandle,
    /// Commits held back because their client buffer is not ready yet.
    waiting_buffers: crate::buffer_gate::Waiting,
}

#[derive(Debug)]
struct ModalityLogStore {
    switch: crate::display_mode_store::Store,
    path: std::path::PathBuf,
    otlp_endpoint: Option<crate::modality_log::otlp::Endpoint>,
    curl_available: Option<bool>,
}

#[derive(Debug)]
struct SpeechLogStore {
    path: std::path::PathBuf,
    retention_days: u32,
    pruned_at_unix_ms: u64,
}

impl SpeechLogStore {
    const PRUNE_EVERY_MS: u64 = 3_600_000;

    fn prune(&mut self) -> std::io::Result<u64> {
        let now = crate::modality_log::unix_ms_now();
        self.pruned_at_unix_ms = now;
        crate::speech_log::prune(&self.path, self.retention_days, now)
    }

    fn prune_due(&self) -> bool {
        crate::modality_log::unix_ms_now().saturating_sub(self.pruned_at_unix_ms) >= Self::PRUNE_EVERY_MS
    }
}

#[derive(Debug)]
struct SpeechStop {
    stopped_at: core::time::Duration,
    pad_layer: &'static str,
    held_buttons: Vec<String>,
    hints_offered: u32,
}

#[derive(Debug)]
struct SpeechTake {
    transcript: Option<String>,
    context: crate::speech_log::Context,
    outcome: crate::speech_log::Outcome,
    resolved_action: Option<Action>,
    secret_field: bool,
    undoes: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum InfoNotice {
    #[default]
    Idle,
    Active,
}

#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    #[error("keyboard keymap: {0}")]
    Keymap(#[from] smithay::input::keyboard::Error),
    #[error("keyboard keymap compilation failed")]
    KeymapCompilation,
    #[error("desktop entry refresh worker: {0}")]
    DesktopEntries(#[from] std::io::Error),
}

impl tehuti_core::SpeechContext for Compositor {
    fn speech_state(&self) -> tehuti_core::dispatch::State {
        self.dispatch.clone()
    }

    fn speech_plugin(&self, event: &tehuti_protocol::Event) -> Option<String> {
        self.plugins.as_ref()?.speech_owner(event)
    }
}

impl Compositor {
    /// The compiled map shared by Wayland and X11 clients.
    #[must_use]
    pub fn keymap(&self) -> &str {
        &self.keymap
    }

    /// Updates the client keymap and text-entry key lookup together.
    ///
    /// # Errors
    /// Smithay could not install the compiled map.
    pub fn set_keymap(&mut self, keymap: &xkb::Keymap) -> Result<(), smithay::input::keyboard::Error> {
        let serialized = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
        if self.keymap == serialized {
            return Ok(());
        }
        let releases = self.taps.release_all();
        self.apply_tap_events(releases);
        self.release_client_keys();
        self.keyboard
            .clone()
            .set_keymap_from_string(self, serialized.clone())?;
        self.text_keys = text_keys(keymap);
        self.dead_text_keys = dead_text_keys(keymap);
        self.shortcut_keycodes = (keymap.min_keycode().raw()..=keymap.max_keycode().raw())
            .map(|code| {
                let keycode = Keycode::new(code);
                (keycode, keymap.num_layouts_for_key(keycode))
            })
            .collect();
        self.keymap = serialized;
        Ok(())
    }

    /// Creates the Wayland globals and a seat with one keyboard.
    ///
    /// # Errors
    /// The keyboard keymap fails to load or the desktop entry worker cannot start.
    pub fn new(display: &DisplayHandle) -> Result<Self, SetupError> {
        let compiled = resolve_startup_layout().map_err(|_| SetupError::KeymapCompilation)?;
        Self::with_compiled_layout(display, &compiled)
    }

    /// # Errors
    /// The keyboard keymap fails to load or the desktop entry worker cannot start.
    pub fn new_with_keyboard_layout(
        display: &DisplayHandle,
        environment: &EnvironmentLayout,
        connection: Option<&zbus::blocking::Connection>,
    ) -> Result<Self, SetupError> {
        let compiled = resolve_layout(environment, connection).map_err(|_| SetupError::KeymapCompilation)?;
        Self::with_compiled_layout(display, &compiled)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one flat list of Wayland globals; splitting hides the setup order"
    )]
    fn with_compiled_layout(display: &DisplayHandle, compiled: &CompiledLayout) -> Result<Self, SetupError> {
        let crate::registry::StartupGlobals {
            seat_state,
            mut seat,
            surfaces,
            xdg_shell,
            shm,
            viewporter,
            fractional_scale,
            output_manager,
            data_device,
            primary_selection,
            ext_data_control,
            wlr_data_control,
        } = crate::registry::create_startup_globals(display);
        // Clients repeat held keys themselves; a slow client can miss the release and repeat for a long time.
        // TEHUTI_KEY_REPEAT_RATE=0 turns repeat off.
        let repeat = |name: &str, default: i32| {
            std::env::var(name)
                .ok()
                .and_then(|value| value.parse().ok())
                .filter(|value| *value >= 0)
                .unwrap_or(default)
        };
        let keyboard = seat.add_keyboard(
            compiled.chosen.names.to_xkb_config(),
            repeat("TEHUTI_KEY_REPEAT_DELAY", 200),
            repeat("TEHUTI_KEY_REPEAT_RATE", 25),
        )?;
        let pointer = seat.add_pointer();
        let mut compositor = Self {
            menu_config: crate::system_menu::Config::default(),
            display_holders: None,
            headless: None,
            holders_cache: Vec::new(),
            exit_hold: None,
            failures: std::sync::mpsc::channel(),
            start_time: Instant::now(),
            pointer,
            pointer_location: (100.0, 100.0).into(),
            mouse_mode: false,
            space: Space::default(),
            output: None,
            // Agent launchers title windows Claude/Codex[: project]; mirror them until compositor config exists.
            dispatch: tehuti_core::dispatch::State::new(
                tehuti_core::State::new().with_bar_agents(bar_agents()),
            ),
            settings_display: crate::settings::Display::default(),
            bar_font_store: None,
            modality_log_store: None,
            modality_log_otlp_dropped: None,
            controller_names: Vec::new(),
            disabled_controllers: Vec::new(),
            recentre_requests: Vec::new(),
            corner: bar_corner::Readings::default(),
            input_choices: None,
            saved_update_channel: None,
            volume: None,
            update_manager: None,
            brightness: None,
            brightness_connector: None,
            remote_host_listing: None,
            microphone_listing: None,
            injected_clock: None,
            driver_clock: crate::driver::Clock::Live,
            driver_elapsed: core::time::Duration::ZERO,
            control_inputs: std::collections::VecDeque::new(),
            control_sequence: 0,
            previous_tick: Instant::now(),
            dim_elapsed: core::time::Duration::ZERO,
            focus_outline_ids: core::array::from_fn(|_| smithay::backend::renderer::element::Id::new()),
            step_mark_ids: core::array::from_fn(|_| smithay::backend::renderer::element::Id::new()),
            popups: smithay::desktop::PopupManager::default(),
            xdg_role_surfaces: std::collections::HashMap::new(),
            new_role_surface: None,
            plugins: None,
            quit_requested: false,
            session_restore: SessionRestore::Ready,
            session_exit_status: None,
            restart: Restart::None,
            speech_process: None,
            testing: crate::speech::Testing::default(),
            confirmation: crate::secret_confirmation::SecretConfirmation::new(),
            window_focus: None,
            unfocused_window: None,
            notice_until: None,
            taps: tehuti_core::tap_hold::TapHold::default(),
            pending_sequence: PendingSequence::default(),
            taps_on_wall_clock: false,
            notice_text: None,
            info_notice: InfoNotice::Idle,
            quick_info: crate::quick_info::Source::system(),
            media: None,
            recording_failure: None,
            workspace_feedback: crate::workspace_feedback::Feedback::default(),
            launcher: crate::launcher::Session::new()?,
            context_files: Vec::new(),
            placement: crate::window_placement::Placement::new(),
            desktop_view: DesktopView::Windows,
            launch_socket: None,
            speech_context: None,
            speech_resolver: None,
            modality_log: None,
            speech_log_store: None,
            speech_log: None,
            speech_takes: Vec::new(),
            speech_stop: None,
            held_buttons: Vec::new(),
            closing: closing::Requests::default(),
            closed_apps: Vec::new(),
            speech_title: String::new(),
            warned_hotwords: crate::speech_vocabulary::OverCapWarned::default(),
            surfaces,
            xdg_shell_state: xdg_shell,
            decoration_state: None,
            shm_state: shm,
            _viewporter_state: viewporter,
            _fractional_scale_state: fractional_scale,
            dmabuf: crate::rendering::DmabufSupport::default(),
            waiting_buffers: crate::buffer_gate::Waiting::default(),
            recording: None,
            recording_runtime: None,
            timeline_level: crate::timeline_level::TimelineLevel::default(),
            last_kept_sticks: None,
            close_invitation_written: crate::timeline_level::CloseWritten::Not,
            capture_source: crate::screenshot::CaptureSource::default(),
            _output_manager_state: output_manager,
            seat_state,
            data_device_state: data_device,
            primary_selection_state: primary_selection,
            ext_data_control,
            wlr_data_control,
            primary_selection_source: None,
            pending_primary_source: None,
            keyboard,
            key_activity: loop_stalls::KeyActivity::default(),
            controller_session: tehuti_core::controller::State::default(),
            seat,
            shortcut_keycodes: Vec::new(),
            text_keys: std::collections::HashMap::new(),
            dead_text_keys: std::collections::HashMap::new(),
            context_layouts: ContextLayouts::new(compiled),
            keymap: String::new(),
            text_input: crate::text_input::TextInput::default(),
            capture_sessions: crate::image_capture::Sessions::default(),
            keyboard_reserved: 0,
            focus_change_dispatch: None,
            held_pad_keys: Vec::new(),
            meta_held: Vec::new(),
            consumed_host_keys: Vec::new(),
            overlay_host_keys: Vec::new(),
            virtual_pad_buttons: Vec::new(),
            chord_buttons: Vec::new(),
            virtual_pad_talk: Vec::new(),
            display: display.clone(),
        };
        compositor.set_keymap(&compiled.keymap)?;
        let (names, locked, current) = crate::wallpaper::choices();
        let _rejection = compositor.dispatch(DispatchInput::Wallpapers {
            names,
            locked,
            current,
        });
        match crate::system_menu::load() {
            Ok(config) => compositor.menu_config = config,
            Err(error) => compositor.show_notice(&format!("MENU CONFIG: {error}")),
        }
        compositor.announce_menu_config();
        compositor.rebuild_destinations();
        Ok(compositor)
    }

    const fn advance_clocks(&mut self, elapsed: core::time::Duration) {
        self.dim_elapsed = self.dim_elapsed.saturating_add(elapsed);
        if !matches!(self.driver_clock, crate::driver::Clock::Live) {
            self.driver_elapsed = self.driver_elapsed.saturating_add(elapsed);
        }
    }

    fn clock_now(&self) -> Instant {
        if let Some(InjectedClock(clock)) = &self.injected_clock {
            return clock();
        }
        if matches!(self.driver_clock, crate::driver::Clock::Live) {
            Instant::now()
        } else {
            self.start_time
                .checked_add(self.driver_elapsed)
                .unwrap_or(self.start_time)
        }
    }

    fn clock_elapsed(&self) -> core::time::Duration {
        self.clock_now().saturating_duration_since(self.start_time)
    }

    fn tap_elapsed(&self) -> core::time::Duration {
        if self.taps_on_wall_clock && self.injected_clock.is_none() {
            Instant::now().saturating_duration_since(self.start_time)
        } else {
            self.clock_elapsed()
        }
    }

    pub const fn time_taps_on_wall_clock(&mut self) {
        self.taps_on_wall_clock = true;
    }

    pub(crate) const fn set_driver_input(&mut self, active: bool) {
        self.driver_clock = if active {
            crate::driver::Clock::Synthetic
        } else {
            crate::driver::Clock::Manual
        };
    }

    /// Stops reading the wall clock: time then advances only through `Event::Tick`.
    pub const fn use_driver_clock(&mut self) {
        self.driver_clock = crate::driver::Clock::Manual;
    }

    pub(crate) fn driver_action(&mut self, action: &Action) {
        self.apply(action);
    }

    pub(crate) fn driver_scene(&self) -> serde_json::Value {
        use serde_json::json;
        let desktop_shown = self.desktop_shown();
        let focused = self.focused_identity();
        let windows: Vec<_> = self.placement.placed(|_| 0.0).iter().map(|placed| {
            let window = placed.window;
            let (app_id, title) = window.toplevel().and_then(|surface| self.focus_event(surface)).and_then(|event| {
                if let Event::Focus { app_id, title } = event { Some((app_id, title)) } else { None }
            }).unwrap_or_default();
            let visible = self.space.element_location(window).is_some();
            let location = self.space.element_location(window).unwrap_or_default();
            let size = window.layout_size();
            json!({"id": placed.identity, "app_id": app_id, "title": title, "mapped": window.mapped(), "visible": visible,
                "focused": !desktop_shown && placed.focused, "geometry": {"x": location.x, "y": location.y, "width": size.w, "height": size.h}})
        }).collect();
        let launcher = self.choice_list().filter(|list| list.is_open()).map(|list| {
            let rows: Vec<_> = list
                .candidates()
                .iter()
                .map(|row| json!({"name": row.candidate.name, "meta": row.candidate.meta}))
                .collect();
            let selected = match list.selected() {
                Some(tehuti_core::choice_list::Choice::Candidate(index)) => json!(index),
                Some(tehuti_core::choice_list::Choice::Create) => json!("create"),
                None => serde_json::Value::Null,
            };
            json!({"rows": rows, "selection": selected, "layout": self.output.as_ref().and_then(smithay::output::Output::current_mode).and_then(|mode| crate::choice_list::scene(list, self.pad_family(), (mode.size.w, mode.size.h)))})
        });
        let bar: Vec<_> = self
            .voice_bar()
            .segments()
            .iter()
            .map(|segment| segment.text.clone())
            .collect();
        let ticker = self.voice_bar().ticker().map(|view| {
            view.entries
                .iter()
                .map(|entry| entry.text(|_| false))
                .collect::<Vec<_>>()
        });
        let command_overlay = self.command_overlay_scene();
        json!({"version": 1, "clock_ms": self.driver_elapsed.as_millis(), "windows": windows, "focus": focused,
            "level": format!("{:?}", self.dispatch.core().level()), "launcher": launcher,
            "overlays": {"keyboard": self.on_screen_keyboard().is_open(), "settings": self.settings().open, "menu": self.dispatch.core().menu().is_some(), "command_overlay": self.command_overlay().is_some()},
            "command_overlay": command_overlay,
            "choice": self.choice_scene(), "bar_font": self.voice_bar().font.label(),
            "speech_ready": self.speech_ready(), "test_speech": self.speech_scene(),
            "keyboard": self.on_screen_keyboard().is_open(), "notice": self.visible_notice_text(), "bar": bar, "ticker": ticker,
            "menu_text": self.dispatch.core().menu().map(|menu| menu.clone().with_recording(self.recording_active()).text()),
            "notices": tehuti_core::overlay::STACK.into_iter().filter_map(|layer| self.overlay_notice(layer)).collect::<Vec<_>>(),
            "update": self.update_scene(),
            "update_confirmation": self.dispatch.update_confirmation_text(),
            "text_faults": self.text_faults_scene(),
            "desktop_shown": self.desktop_shown(),
            "recording": self.recording_active()})
    }

    fn text_faults_scene(&self) -> Vec<serde_json::Value> {
        let on_screen = self.surfaces_on_screen();
        crate::text_faults::scene(|surface| on_screen.shows(surface))
    }

    fn surfaces_on_screen(&self) -> SurfacesOnScreen {
        SurfacesOnScreen {
            notice: self.visible_notice().is_some(),
            settings: self.settings().open,
            list: self
                .choice_list()
                .is_some_and(tehuti_core::choice_list::List::is_open),
            choice: self.choice().is_some_and(tehuti_core::choice::Open::is_open)
                || self.guide_preview().is_some(),
            command_overlay: self.command_overlay().is_some(),
            adjuster: self.adjuster().is_some_and(|gauge| !gauge.is_stepper()),
            keyboard: self.on_screen_keyboard().is_open(),
        }
    }

    fn choice_scene(&self) -> Option<serde_json::Value> {
        let choice = self.choice().filter(|open| open.is_open())?.choice();
        let entries: Vec<_> = choice
            .entries()
            .iter()
            .map(|entry| entry.label.as_str())
            .collect();
        Some(serde_json::json!({"question": choice.question(), "entries": entries}))
    }

    fn speech_scene(&self) -> Option<serde_json::Value> {
        let screen = self.speech_screen()?;
        let trial = screen.trial.as_ref();
        Some(serde_json::json!({
            "guide": screen.guide.map(|step| format!("{step:?}")),
            "passed": trial.map(|result| result.passed),
            "fallback": trial.and_then(|result| result.run.as_ref()).map(|run| run.fallback)
        }))
    }

    fn update_scene(&self) -> serde_json::Value {
        use serde_json::json;
        let updates = &self.settings().updates;
        let menu_settings_marker = self
            .system_menu()
            .map(|menu| menu.settings_marker_line().is_some());
        json!({
            "available": updates.available,
            "installed": updates.installed,
            "previous": updates.previous,
            "bar_marker": self.voice_bar().update_marker(),
            "menu_settings_marker": menu_settings_marker,
            "updates_tab_marker": updates.marked(),
            "install_enabled": crate::settings::updates_row(updates, tehuti_core::dispatch::UpdatesRow::Install).2,
            "restart_ready": updates.restart_ready,
        })
    }

    fn command_overlay_scene(&self) -> Option<serde_json::Value> {
        use serde_json::json;
        let overlay = self.command_overlay()?;
        let groups: Vec<_> = overlay
            .groups()
            .iter()
            .map(|group| {
                let entries: Vec<_> = group
                    .items
                    .iter()
                    .map(|item| {
                        json!({
                            "pad": item.pad_text(),
                            "voice": item.voice,
                            "result": item.result_text(),
                            "text": item.display_text(),
                        })
                    })
                    .collect();
                json!({
                    "kind": group.kind.as_str(),
                    "title": group.title,
                    "entries": entries,
                })
            })
            .collect();
        let (selected_group, selected_entry) = overlay.selected().map_or(
            (serde_json::Value::Null, serde_json::Value::Null),
            |(group, entry)| (json!(group), json!(entry)),
        );
        Some(json!({
            "selected_group": selected_group,
            "selected_entry": selected_entry,
            "groups": groups,
        }))
    }

    #[must_use]
    pub fn command_overlay(&self) -> Option<tehuti_core::command_overlay::CommandOverlay> {
        self.dispatch.command_overlay()
    }

    /// The system menu config in use.
    #[must_use]
    pub const fn menu_config(&self) -> &crate::system_menu::Config {
        &self.menu_config
    }

    /// Replaces the system menu with a freshly loaded config; a failed load keeps the old menu.
    pub fn reload_menu_config(&mut self, loaded: std::io::Result<crate::system_menu::Config>) {
        match loaded {
            Ok(config) => {
                self.menu_config = config;
                self.announce_menu_config();
                self.rebuild_destinations();
            }
            Err(error) => {
                tracing::warn!(%error, "menu config reload failed; keeping the previous menu");
                self.show_notice(&format!(
                    "MENU CONFIG: {}",
                    crate::contexts::short_error(&error.to_string())
                ));
            }
        }
    }

    /// Where `/proc` is read and which device to look for holders of.
    pub fn set_display_holders(&mut self, proc_root: std::path::PathBuf, device: std::path::PathBuf) {
        self.display_holders = Some((proc_root, device));
        self.scan_display_holders();
    }

    /// Installs the release update manager, loads local tags and offers rollback after repeated failed starts.
    pub fn set_update_manager(&mut self, mut manager: crate::update::Manager) {
        let (info, offer_rollback) = manager.initial_state(crate::update::unix_now_secs());
        if let Some(channel) = self.saved_update_channel {
            let _changed = manager.switch_channel(channel);
        } else if let Some(channel) = manager.channel() {
            let _channel_rejection = self.dispatch(DispatchInput::UpdateChannel(channel));
        }
        self.update_manager = Some(manager);
        let _info_rejection = self.dispatch(DispatchInput::ReleaseInfo(info));
        if offer_rollback {
            let _offer_rejection = self.dispatch(DispatchInput::OfferRollback);
        }
        self.refresh_speech_vocabulary();
    }

    fn switch_update_channel(&mut self, channel: tehuti_core::update::Channel) {
        self.saved_update_channel = Some(channel);
        self.save_input_choice(|store| store.set_update_channel(channel));
        let changed = self
            .update_manager
            .as_mut()
            .is_some_and(|manager| manager.switch_channel(channel));
        if changed && self.update_state().info().available.is_some() {
            let info = tehuti_core::update::ReleaseInfo {
                available: None,
                ..self.update_state().info().clone()
            };
            let _rejection = self.dispatch(DispatchInput::ReleaseInfo(info));
            self.refresh_speech_vocabulary();
        }
    }

    /// Starts a non-blocking release check via `tehuti-update --check`.
    pub fn check_for_updates(&mut self) {
        if let Some(manager) = self.update_manager.as_mut() {
            manager.start_check();
        }
    }

    /// Marks the running session healthy so clean exits never count as failed starts.
    pub fn mark_session_healthy(&mut self) {
        if let Some(manager) = self.update_manager.as_mut() {
            manager.mark_healthy();
        }
    }

    /// Sets release metadata for the update flow in `docs/releases.md`.
    pub fn set_release_info(&mut self, info: tehuti_core::update::ReleaseInfo) {
        let _rejection = self.dispatch(DispatchInput::ReleaseInfo(info));
        self.refresh_speech_vocabulary();
    }

    /// Opens the repeated-failed-starts rollback offer directly, for tests.
    pub fn offer_rollback(&mut self) {
        let _rejection = self.dispatch(DispatchInput::OfferRollback);
    }

    /// Current release badge and update confirmation state.
    #[must_use]
    pub const fn update_state(&self) -> &tehuti_core::update::UpdateState {
        self.dispatch.update()
    }

    fn apply_update(&mut self) {
        let started = self
            .update_manager
            .as_mut()
            .ok_or_else(|| "TEHUTI-UPDATE NOT CONFIGURED".to_owned())
            .and_then(crate::update::Manager::start_apply);
        match started {
            Ok(()) => self.show_notice("UPDATING..."),
            Err(reason) => {
                tracing::warn!(%reason, "update could not start");
                let _rejection = self.dispatch(DispatchInput::UpdateFinished(
                    tehuti_core::update::Outcome::Failed(reason.clone()),
                ));
                self.show_notice(&format!("UPDATE FAILED: {reason}"));
            }
        }
    }

    fn apply_rollback(&mut self) {
        let started = self
            .update_manager
            .as_mut()
            .ok_or_else(|| "TEHUTI-UPDATE NOT CONFIGURED".to_owned())
            .and_then(crate::update::Manager::start_rollback);
        match started {
            Ok(()) => self.show_notice("ROLLING BACK..."),
            Err(reason) => {
                tracing::warn!(%reason, "rollback could not start");
                let _rejection = self.dispatch(DispatchInput::UpdateFinished(
                    tehuti_core::update::Outcome::Failed(reason.clone()),
                ));
                self.show_notice(&format!("ROLLBACK FAILED: {reason}"));
            }
        }
    }

    fn poll_update(&mut self) {
        let elapsed = self.clock_elapsed();
        let (checked, finished) = {
            let Some(manager) = self.update_manager.as_mut() else {
                return;
            };
            manager.poll_healthy(elapsed);
            (manager.poll_check_with_replies(), manager.poll_action())
        };
        if let Some((result, responders)) = checked {
            match &result {
                Ok(info) => self.set_release_info(info.clone()),
                Err(error) if !responders.is_empty() || crate::update::offline(error) => {
                    tracing::warn!(%error, "release check failed");
                }
                Err(error) => crate::outside::notice(error.clone()),
            }
            for sender in responders {
                let _sent = sender.send(
                    result
                        .as_ref()
                        .map(|_| self.update_status())
                        .map_err(Clone::clone),
                );
            }
        }
        if let Some(result) = finished {
            match result {
                crate::update::ActionResult::Updated { installed, previous } => {
                    let label = installed.as_deref().map_or_else(
                        || "UPDATED: RESTART TEHUTI".to_owned(),
                        |tag| format!("UPDATED TO {}: RESTART TEHUTI", tag.to_ascii_uppercase()),
                    );
                    let _rejection = self.dispatch(DispatchInput::UpdateFinished(
                        tehuti_core::update::Outcome::Updated { installed, previous },
                    ));
                    self.show_notice(&label);
                    self.refresh_speech_vocabulary();
                }
                crate::update::ActionResult::RolledBack { installed, previous } => {
                    let label = installed.as_deref().map_or_else(
                        || "ROLLED BACK: RESTART TEHUTI".to_owned(),
                        |tag| format!("ROLLED BACK TO {}: RESTART TEHUTI", tag.to_ascii_uppercase()),
                    );
                    let _rejection = self.dispatch(DispatchInput::UpdateFinished(
                        tehuti_core::update::Outcome::RolledBack { installed, previous },
                    ));
                    self.show_notice(&label);
                    self.refresh_speech_vocabulary();
                }
                crate::update::ActionResult::Failed { action, reason } => {
                    tracing::warn!(%action, %reason, "update action failed");
                    let _rejection = self.dispatch(DispatchInput::UpdateFinished(
                        tehuti_core::update::Outcome::Failed(reason.clone()),
                    ));
                    self.show_notice(&format!("{action} FAILED: {reason}"));
                }
            }
        }
    }

    /// Reads `/proc` for processes of this user, other than Tehuti, holding the display device.
    fn scan_display_holders(&mut self) {
        self.holders_cache = self
            .display_holders
            .as_ref()
            .map_or_default(|(proc_root, device)| {
                let found = crate::drm_holders::find(proc_root, device);
                let mine =
                    crate::drm_holders::owned_by(proc_root, &found, rustix::process::getuid().as_raw());
                crate::drm_holders::closable(&mine, std::process::id())
            });
        self.refresh_menu_hidden();
    }

    /// Menu rows with nothing to do: the close row shows only while a holder was seen.
    fn menu_hidden(&self) -> Vec<tehuti_core::menu::Command> {
        let mut hidden = self.menu_config.hidden();
        if self.holders_cache.is_empty() {
            hidden.push(tehuti_core::menu::Command::CloseHolder);
        }
        hidden
    }

    fn refresh_menu_hidden(&mut self) {
        let hidden = self.menu_hidden();
        self.dispatch.core_mut().set_menu_hidden(hidden);
    }

    /// Raises the notice for skipped menu entries and gives the core the configured entries.
    fn announce_menu_config(&mut self) {
        let notices = self.menu_config.notices().join("\n");
        if !notices.is_empty() {
            tracing::warn!(%notices, "invalid menu entries skipped");
            self.show_notice(&notices);
        }
        let hidden = self.menu_hidden();
        self.dispatch
            .core_mut()
            .set_menu_entries(self.menu_config.labels());
        self.dispatch.core_mut().set_menu_hidden(hidden);
    }

    /// Installs contexts before accepting clients.
    pub fn set_contexts(&mut self, mut contexts: Vec<tehuti_protocol::Context>) {
        crate::speech_vocabulary::configure_projects(&mut contexts, &self.launcher.paths().projects);
        self.context_layouts.load(&contexts);
        let dropped = self
            .dispatch
            .replace_core(tehuti_core::State::with_contexts(contexts).with_bar_agents(bar_agents()));
        for effect in dropped {
            let _reply = self.run_effect(effect);
        }
        if let Some(key) = self.settings().input.active_controller.clone() {
            self.activate_controller(key);
        }
        let hidden = self.menu_hidden();
        self.dispatch
            .core_mut()
            .set_menu_entries(self.menu_config.labels());
        self.dispatch.core_mut().set_menu_hidden(hidden);
        self.window_focus = None;
        self.sync_window_focus();
        self.rebuild_destinations();
    }

    /// Installs contexts with their files before accepting clients.
    pub fn set_context_files(&mut self, files: Vec<(std::path::PathBuf, tehuti_protocol::Context)>) {
        self.set_contexts(files.iter().map(|(_, context)| context.clone()).collect());
        let skipped = files.iter().flat_map(|(path, context)| {
            context
                .skipped_phrases()
                .iter()
                .map(|message| crate::contexts::LoadError {
                    path: path.clone(),
                    message: message.clone(),
                })
        });
        let skipped: Vec<_> = skipped.collect();
        for warning in &skipped {
            tracing::warn!(%warning, "speech phrase skipped");
        }
        if let Some(notice) = crate::contexts::LoadError::phrase_notice_for(&skipped) {
            self.show_notice(&notice);
        }
        self.context_files = files;
    }

    /// Names ticker buttons after the pad that sent the latest input.
    pub fn set_pad_family(&mut self, family: tehuti_core::pad::PadFamily) {
        self.dispatch.core_mut().set_pad_family(family);
    }

    /// The installed contexts, in priority order.
    #[must_use]
    pub fn contexts(&self) -> &[tehuti_protocol::Context] {
        self.dispatch.core().contexts()
    }

    /// Applies a context reload. A failed reload keeps the current set and names the file.
    pub fn reload_contexts(
        &mut self,
        reload: Result<Vec<tehuti_protocol::Context>, crate::contexts::LoadError>,
    ) {
        match reload {
            Ok(mut contexts) => {
                crate::speech_vocabulary::configure_projects(&mut contexts, &self.launcher.paths().projects);
                tracing::info!(count = contexts.len(), "contexts reloaded");
                self.context_layouts.load(&contexts);
                self.dispatch.replace_contexts(contexts);
                self.sync_keyboard_layout(self.keyboard.current_focus().as_ref());
                self.sync_destination_windows();
                self.update_window_dimming();
                self.show_notice("CONTEXTS RELOADED");
                self.rebuild_destinations();
            }
            Err(error) => {
                tracing::warn!(%error, "context reload failed; keeping the current contexts");
                self.show_notice(&error.notice());
            }
        }
    }

    /// Applies a reload. A skipped file keeps its last good version; each skipped file
    /// and dropped phrase is logged, and the last of them is named in a notice.
    pub fn apply_reload(&mut self, reload: Result<crate::contexts::Reloaded, crate::contexts::LoadError>) {
        match reload {
            Ok(reloaded) => {
                let crate::contexts::Reloaded {
                    contexts,
                    paths,
                    skipped,
                    phrase_warnings,
                } = reloaded;
                let mut files: Vec<_> = paths.into_iter().zip(contexts).collect();
                for error in &skipped {
                    if let Some(kept) = self.context_files.iter().find(|(path, _)| *path == error.path) {
                        files.push(kept.clone());
                    }
                }
                files.sort_by(|left, right| left.0.cmp(&right.0));
                self.reload_contexts(Ok(files.iter().map(|(_, context)| context.clone()).collect()));
                self.context_files = files;
                for error in &skipped {
                    tracing::warn!(%error, "context skipped on reload; keeping its last good version");
                }
                for warning in &phrase_warnings {
                    tracing::warn!(%warning, "speech phrase skipped on reload");
                }
                if let Some(error) = skipped.last() {
                    self.show_notice(&error.notice());
                } else if let Some(notice) = crate::contexts::LoadError::phrase_notice_for(&phrase_warnings) {
                    self.show_notice(&notice);
                }
            }
            Err(error) => self.reload_contexts(Err(error)),
        }
    }

    #[must_use]
    pub fn initialized_plugins(&self) -> usize {
        self.plugins
            .as_ref()
            .map_or(0, crate::plugins::Plugins::initialized_count)
    }

    /// Plugin decisions the core still holds a fallback for.
    #[must_use]
    pub const fn pending_plugin_decisions(&self) -> usize {
        self.dispatch.core().pending_decisions()
    }

    pub fn set_plugins(&mut self, plugins: crate::plugins::Plugins) {
        self.plugins = Some(plugins);
    }

    pub fn set_secret_provider(&mut self, provider: Box<dyn tehuti_core::secret::SecretProvider>) {
        self.confirmation.set_provider(provider);
    }

    pub(crate) fn apply_plugin_action(&mut self, action: &Action) {
        if !self.quit_requested {
            self.apply(action);
        }
    }

    pub(crate) fn plugin_reply(
        &mut self,
        key: tehuti_core::plugin::RequestKey,
        result: Result<Vec<Action>, String>,
    ) -> Option<tehuti_core::plugin::Rejection> {
        self.dispatch(DispatchInput::PluginReply { key, result })
    }

    pub(crate) fn plugin_handled(&mut self, key: tehuti_core::plugin::RequestKey) {
        drop(self.dispatch(DispatchInput::PluginHandled { key }));
    }

    pub fn set_speech(&mut self, mut process: crate::speech::SpeechProcess) {
        if let Err(error) = process.set_vocabulary(&self.destination_vocabulary()) {
            tracing::warn!(%error, "speech vocabulary unavailable");
        }
        process.set_engine(self.settings().input.speech_engine);
        self.testing.load(Some(&process));
        self.speech_process = Some(process);
    }

    /// Configures the shell's discovery directories and rebuilds its table.
    pub fn configure_destinations(&mut self, paths: crate::destinations::Paths) {
        self.launcher.configure(paths);
        self.rebuild_destinations();
    }

    /// Rebuilds the destination table from its discovery directories.
    pub fn refresh_destinations(&mut self) {
        self.rebuild_destinations();
    }

    /// The discovery directories the destination table reads.
    #[must_use]
    pub const fn destination_paths(&self) -> &crate::destinations::Paths {
        self.launcher.paths()
    }

    #[must_use]
    pub const fn destinations(&self) -> &crate::destinations::Table {
        self.launcher.table()
    }

    fn rebuild_destinations(&mut self) {
        match self.launcher.rebuild(
            self.dispatch.core().contexts(),
            &self.menu_hidden(),
            &self.placement.snapshot(),
        ) {
            Ok(app_names) => {
                self.dispatch.core_mut().set_app_names(app_names);
                self.sync_destination_windows();
            }
            Err(error) => {
                tracing::warn!(%error, "destination reload failed");
                self.show_notice("DESTINATION CONFIG ERROR");
            }
        }
        self.refresh_speech_vocabulary();
    }

    fn speech_hotwords(&mut self) -> Vec<String> {
        let own = self
            .speech_context
            .as_deref()
            .and_then(|app_id| tehuti_core::own_context(self.contexts(), app_id, &self.speech_title));
        let context_hotwords = own
            .into_iter()
            .chain(self.contexts().iter().filter(|context| context.app_id() == "*"))
            .flat_map(|context| context.hotwords().iter().cloned())
            .collect();
        let plugin_hints = self
            .speech_context
            .as_deref()
            .zip(self.plugins.as_ref())
            .map_or_default(|(app_id, plugins)| plugins.speech_hints(app_id));
        let (hotwords, dropped) = crate::speech_vocabulary::hotwords(context_hotwords, plugin_hints);
        if dropped > 0
            && let Some(app_id) = self.speech_context.as_deref()
            && self.warned_hotwords.first_time(app_id)
        {
            tracing::warn!(
                cap = crate::speech_vocabulary::MAX_HOTWORDS,
                dropped,
                app_id,
                "speech hotwords over the cap; dropped the latest plugin hints"
            );
        }
        hotwords
    }

    fn destination_vocabulary(&mut self) -> Vec<String> {
        let mut words = self
            .launcher
            .table()
            .vocabulary_for(self.speech_context.as_deref());
        let own = self
            .speech_context
            .as_deref()
            .and_then(|app_id| tehuti_core::own_context(self.contexts(), app_id, &self.speech_title));
        let contexts: Vec<_> = self
            .contexts()
            .iter()
            .filter(|context| context.app_id() == "*" || own.is_some_and(|own| core::ptr::eq(own, *context)))
            .cloned()
            .collect();
        let project_names = crate::speech_vocabulary::directory_names(&self.launcher.paths().projects);
        let mut ordered = self.speech_hotwords();
        ordered.push(tehuti_core::update::UPDATE_PHRASE.into());
        if self.dispatch.update().previous().is_some() {
            ordered.push(tehuti_core::update::PREVIOUS_VERSION_PHRASE.into());
        }
        ordered.append(&mut words);
        ordered.extend(
            crate::speech_vocabulary::load(&contexts)
                .into_iter()
                .filter(|word| !project_names.contains(word)),
        );
        crate::speech_vocabulary::bounded(ordered)
    }

    /// The invoke words plugins currently supply to the core, for tests.
    #[must_use]
    pub fn plugin_invoke_words(&mut self) -> Vec<String> {
        self.dispatch.core_mut().plugin_invoke_words()
    }

    pub(crate) fn refresh_speech_vocabulary(&mut self) {
        if let Some(plugins) = &self.plugins {
            for (plugin, words) in plugins.invoke_words(self.speech_context.as_deref()) {
                self.dispatch.core_mut().set_plugin_invoke_words(plugin, words);
            }
        }
        if self.speech_process.is_some() {
            let words = self.destination_vocabulary();
            if let Some(process) = &mut self.speech_process
                && let Err(error) = process.set_vocabulary(&words)
            {
                tracing::warn!(%error, "speech vocabulary unavailable");
            }
        }
    }

    #[must_use]
    pub const fn speech_capture(&self) -> &tehuti_core::speech::SpeechState {
        self.dispatch.capture()
    }

    #[must_use]
    pub fn speech_ready(&self) -> bool {
        self.speech_process
            .as_ref()
            .is_some_and(crate::speech::SpeechProcess::is_ready)
    }

    #[must_use]
    pub fn speech_notice_visible(&self) -> bool {
        self.recording_failure.is_some() || self.notice_until.is_some_and(|until| self.clock_now() < until)
    }

    #[must_use]
    pub fn visible_notice_text(&self) -> Option<String> {
        self.visible_notice().map(|(_, text)| text)
    }

    #[must_use]
    pub fn visible_notice_marker(&self) -> Option<usize> {
        let (layer, _) = self.visible_notice()?;
        (layer == tehuti_core::overlay::Overlay::SystemMenu)
            .then(|| self.system_menu()?.settings_marker_line())
            .flatten()
    }

    #[must_use]
    pub fn visible_notice(&self) -> Option<(tehuti_core::overlay::Overlay, String)> {
        tehuti_core::overlay::STACK
            .into_iter()
            .find_map(|layer| self.overlay_notice(layer).map(|text| (layer, text)))
    }

    fn overlay_notice(&self, layer: tehuti_core::overlay::Overlay) -> Option<String> {
        use tehuti_core::overlay::Overlay;
        match layer {
            Overlay::UpdateConfirmation => self.dispatch.update_confirmation_text(),
            Overlay::SystemMenu => self.system_menu().map(|menu| menu.text()),
            Overlay::Secret => self.secret_confirmation_text(),
            Overlay::SecretUnavailable => self
                .confirmation
                .unavailable(self.clock_elapsed())
                .then(|| "SECRET DELIVERY UNAVAILABLE".into()),
            Overlay::Notice if !self.speech_notice_visible() => self.closing_notice(),
            Overlay::Notice => self.speech_notice_visible().then(|| {
                self.recording_failure
                    .clone()
                    .or_else(|| self.notice_text.clone())
                    .unwrap_or_else(|| "NO SPEECH MAPPING".into())
            }),
            Overlay::MouseNotice => self.mouse_mode.then(|| "🖱".into()),
            Overlay::Adjuster
            | Overlay::Cursor
            | Overlay::Settings
            | Overlay::CommandOverlay
            | Overlay::ChoiceList
            | Overlay::Bar
            | Overlay::Keyboard
            | Overlay::Mouse
            | Overlay::Application => None,
        }
    }

    pub fn speech_input(&mut self, input: tehuti_core::speech::SpeechInput) {
        self.note_speech_ready(&input);
        let _rejection = self.dispatch(DispatchInput::Speech(input));
    }

    pub fn enable_speech_guide(&mut self, state: std::path::PathBuf) {
        let new = self.input_choices.as_ref().is_some_and(|store| {
            store
                .is_new()
                .inspect_err(|error| tracing::warn!(%error, "speech guide unavailable"))
                .unwrap_or(false)
        });
        if new && !state.join("speech-guide").exists() {
            self.testing.guide_directory = Some(state);
        }
    }

    const fn note_speech_ready(&mut self, input: &tehuti_core::speech::SpeechInput) {
        match input {
            tehuti_core::speech::SpeechInput::Available => self.testing.ready = true,
            tehuti_core::speech::SpeechInput::Unavailable => self.testing.ready = false,
            tehuti_core::speech::SpeechInput::Press
            | tehuti_core::speech::SpeechInput::Release
            | tehuti_core::speech::SpeechInput::Tap
            | tehuti_core::speech::SpeechInput::Cancel
            | tehuti_core::speech::SpeechInput::Disconnected
            | tehuti_core::speech::SpeechInput::Interim { .. }
            | tehuti_core::speech::SpeechInput::Transcript { .. }
            | tehuti_core::speech::SpeechInput::Failed { .. } => {}
        }
    }

    fn open_waiting_guide(&mut self) {
        if !self.testing.ready || !self.dispatch.speech_guide_fits() {
            return;
        }
        let Some(directory) = self.testing.guide_directory.take() else {
            return;
        };
        match crate::input_choice_store::Store::mark_first_run(&directory) {
            Ok(true) => self.dispatch.start_speech_guide(),
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, "speech guide stays closed"),
        }
    }

    #[must_use]
    pub fn speech_screen(&self) -> Option<crate::speech::SpeechScreen> {
        let page = self.settings().test_speech.as_ref()?;
        let talk = self
            .dispatch
            .core()
            .talk_buttons()
            .0
            .iter()
            .map(|button| tehuti_core::dispatch::button_label(self.pad_family(), *button))
            .collect::<Vec<_>>()
            .join(" + ");
        Some(self.testing.screen(page, talk))
    }

    fn speech_fixture(&mut self, heard: &str, fallback: bool) {
        let Some(page) = &self.dispatch.settings().test_speech else {
            return;
        };
        let Some(session) = page.session() else { return };
        let Ok(text) = tehuti_protocol::Text::new(heard.into()) else {
            return;
        };
        let reply = crate::speech::SpeechReply {
            input: tehuti_core::speech::SpeechInput::Transcript { session, text },
            run: Some(crate::speech::SpeechRun {
                engine: "whisper".into(),
                location: "local".into(),
                compute: "int8".into(),
                decode_ms: 240,
                fallback,
            }),
        };
        self.testing.remember_run(page, &reply);
        self.speech_input(reply.input);
    }

    fn speech_take_before(&mut self, text: Option<&str>) -> SpeechTake {
        use crate::speech_log::{Context, Outcome};
        let secret_field = text.is_some() && self.dispatch.keyboard().password_field_active();
        let outcome = Outcome::Failed;
        let now = self.modality_stamp().elapsed;
        let (pad_layer, held_buttons, hints_offered, decode_ms) = match self.speech_stop.take() {
            Some(stop) => (
                stop.pad_layer,
                stop.held_buttons,
                stop.hints_offered,
                now.checked_sub(stop.stopped_at)
                    .map(|decode| u64::try_from(decode.as_millis()).unwrap_or(u64::MAX)),
            ),
            None => (
                self.pad_layer(),
                self.held_button_names(),
                self.hints_offered(),
                None,
            ),
        };
        let context = Context {
            app_id: self.speech_context.clone(),
            context: self.speech_context_name(),
            pad_layer: Some(pad_layer.to_owned()),
            held_buttons,
            hints_offered,
            verbs_offered: u32::try_from(
                self.plugins
                    .as_ref()
                    .map_or(0, |plugins| plugins.speech_verbs().len()),
            )
            .unwrap_or(u32::MAX),
            backend: self
                .speech_process
                .as_ref()
                .and_then(crate::speech::SpeechProcess::device)
                .map(crate::speech::SpeechDevice::backend),
            decode_ms,
        };
        SpeechTake {
            transcript: text.map(str::to_owned),
            context,
            outcome,
            resolved_action: None,
            secret_field,
            undoes: !secret_field && text.is_some_and(tehuti_core::unit_verbs::is_scratch_that),
        }
    }

    fn settle_speech(
        &mut self,
        number: Option<u64>,
        said: &tehuti_core::Said,
        outcome: &tehuti_core::SpeechOutcome,
    ) {
        use crate::modality_log::SpeechOutcome as Logged;
        use crate::speech_log::Outcome;
        use tehuti_core::{Said, SpeechOutcome};
        let logged = match (said, outcome) {
            (Said::Secret, _) | (Said::Words { .. }, SpeechOutcome::Typed) => Logged::Dictated,
            (
                Said::Words { .. },
                SpeechOutcome::Ran(_) | SpeechOutcome::Plugin { .. } | SpeechOutcome::NoEffect,
            ) => Logged::Matched,
            (Said::Words { .. }, SpeechOutcome::Unmatched { .. } | SpeechOutcome::Ignored) => {
                Logged::Unmatched
            }
        };
        let stamp = self.modality_stamp();
        if let Some(log) = self.modality_log.as_mut() {
            log.speech(logged, self.speech_context.as_deref(), stamp);
        }
        let Some(number) = number else { return };
        let Some(index) = self.speech_takes.iter().position(|(taken, _)| *taken == number) else {
            return;
        };
        let (_, mut take) = self.speech_takes.remove(index);
        let (words, first) = match said {
            Said::Secret => (None, None),
            Said::Words {
                text, matched, first, ..
            } => (Some((text, matched)), first.as_ref()),
        };
        take.resolved_action = first.cloned();
        take.secret_field = words.is_none();
        take.undoes = take.undoes && words.is_some();
        take.outcome = match (outcome, words) {
            (SpeechOutcome::Ran(_), Some((text, matched))) => Outcome::Verb {
                verb: matched
                    .clone()
                    .unwrap_or_else(|| crate::speech_log::normalized(text.as_str())),
            },
            (SpeechOutcome::NoEffect, Some((text, _))) => Outcome::Verb {
                verb: crate::speech_log::normalized(text.as_str()),
            },
            (SpeechOutcome::Plugin { plugin }, Some(_)) => self
                .plugins
                .as_ref()
                .and_then(|plugins| plugins.plugin_id(*plugin))
                .map_or(Outcome::Failed, |plugin| Outcome::Plugin { plugin }),
            (SpeechOutcome::Unmatched { typed: false } | SpeechOutcome::Ignored, Some(_)) => Outcome::Failed,
            (SpeechOutcome::Typed | SpeechOutcome::Unmatched { typed: true }, _) | (_, None) => {
                Outcome::Typed
            }
        };
        self.record_speech_take(take);
    }

    fn hints_offered(&mut self) -> u32 {
        u32::try_from(self.speech_hotwords().len()).unwrap_or(u32::MAX)
    }

    fn record_speech_take(&mut self, take: SpeechTake) {
        use crate::speech_log::Said;
        let outcome = take.outcome;
        self.prune_speech_log_if_due();
        let stamp = self.modality_stamp();
        if let Some(log) = self.speech_log.as_mut() {
            let _take = log.take(
                take.context,
                outcome,
                Said {
                    transcript: take.transcript.as_deref(),
                    secret_field: take.secret_field,
                    resolved_action: take.resolved_action.as_ref(),
                },
                take.undoes,
                stamp,
            );
        }
    }

    fn prune_speech_log_if_due(&mut self) {
        let Some(store) = self.speech_log_store.as_mut().filter(|store| store.prune_due()) else {
            return;
        };
        let result = store.prune().and_then(|_next| {
            self.speech_log
                .as_mut()
                .map_or(Ok(()), |log| log.sink_mut().reopen())
        });
        if let Err(error) = result {
            tracing::warn!(%error, "speech take log not pruned");
        }
    }

    fn correct_speech_take(&mut self, target: Option<&str>, correction: crate::speech_log::Correction) {
        let stamp = self.modality_stamp();
        if let Some(log) = self.speech_log.as_mut() {
            let _take = log.correct(target, correction, stamp);
        }
    }

    fn speech_context_name(&self) -> Option<String> {
        let own = tehuti_core::own_context(
            self.contexts(),
            self.speech_context.as_deref()?,
            &self.speech_title,
        )?;
        Some(own.label().map_or_else(
            || {
                own.title().map_or_else(
                    || own.app_id().to_owned(),
                    |title| format!("{} / {title}", own.app_id()),
                )
            },
            str::to_owned,
        ))
    }

    fn pad_layer(&self) -> &'static str {
        if self.dispatch.core().menu().is_some() {
            "system_menu"
        } else if self.dispatch.launcher().is_some() {
            "launcher"
        } else if self.dispatch.choice_list().is_some() {
            "choice_list"
        } else if self.dispatch.keyboard().is_open() {
            "keyboard"
        } else if self.dispatch.core().held_stick_modifier().is_some() {
            "sticks"
        } else {
            "application"
        }
    }

    fn held_button_names(&self) -> Vec<String> {
        self.held_buttons.iter().map(|name| button_label(*name)).collect()
    }

    fn note_speech_button(&mut self, name: tehuti_protocol::ButtonName, state: tehuti_protocol::ButtonState) {
        use crate::speech_log::Correction;
        use tehuti_protocol::{ButtonName, ButtonState};
        if state == ButtonState::Released {
            self.held_buttons.retain(|held| *held != name);
            return;
        }
        if self.held_buttons.contains(&name) {
            return;
        }
        self.held_buttons.push(name);
        if self.speech_log.is_none() {
            return;
        }
        if self.pad_layer() != "application" {
            return;
        }
        let target = self.speech_context.clone();
        if name == ButtonName::East {
            self.correct_speech_take(target.as_deref(), Correction::Cancelled);
            return;
        }
        let Some(pressed) = target
            .as_deref()
            .and_then(|app_id| tehuti_core::own_context(self.contexts(), app_id, &self.speech_title))
            .and_then(|context| context.action_for(name))
        else {
            return;
        };
        let stamp = self.modality_stamp();
        if let Some(log) = self.speech_log.as_mut() {
            let _take = log.correct_pad_verb(target.as_deref(), button_label(name), &pressed, stamp);
        }
    }

    fn note_speech_stop(&mut self) {
        self.speech_stop = Some(SpeechStop {
            stopped_at: self.modality_stamp().elapsed,
            pad_layer: self.pad_layer(),
            held_buttons: self.held_button_names(),
            hints_offered: self.hints_offered(),
        });
    }

    fn note_window_closed(&mut self, closing: &ToplevelSurface) {
        let Some(app_id) = toplevel_app_id(closing) else {
            return;
        };
        let app = AppIdentity::new(&app_id);
        let still_open = self.xdg_shell_state.toplevel_surfaces().iter().any(|toplevel| {
            toplevel.wl_surface() != closing.wl_surface()
                && toplevel_app_id(toplevel).is_some_and(|name| app.matches(AppIdentity::new(&name)))
        });
        if still_open {
            return;
        }
        let now = self.modality_stamp().elapsed;
        self.expire_closed_apps(now);
        self.closed_apps
            .retain(|(closed, _)| !app.matches(AppIdentity::new(closed)));
        self.closed_apps.push((app_id, now));
    }

    fn note_window_opened(&mut self, app_id: Option<&str>) {
        let Some(app_id) = app_id else {
            return;
        };
        self.expire_closed_apps(self.modality_stamp().elapsed);
        let app = AppIdentity::new(app_id);
        let Some(index) = self
            .closed_apps
            .iter()
            .position(|(closed, _)| app.matches(AppIdentity::new(closed)))
        else {
            return;
        };
        let (closed, _) = self.closed_apps.remove(index);
        self.correct_speech_take(Some(&closed), crate::speech_log::Correction::Reopened);
    }

    fn expire_closed_apps(&mut self, now: core::time::Duration) {
        self.closed_apps.retain(|(_, closed_at)| {
            now.checked_sub(*closed_at)
                .is_some_and(|since| since <= crate::speech_log::SessionTakeLog::WINDOW)
        });
    }

    pub(crate) fn correct_speech_take_by_osk(&mut self, character_edits: u64, word_edits: u64) {
        use crate::speech_log::Correction;
        let target = self.speech_context.clone();
        if word_edits > 0 {
            self.correct_speech_take(target.as_deref(), Correction::OskWordEdit { edits: word_edits });
        }
        if character_edits > 0 {
            self.correct_speech_take(
                target.as_deref(),
                Correction::OskCharacterEdit {
                    edits: character_edits,
                },
            );
        }
    }

    pub fn load_speech_log(
        &mut self,
        switch: &crate::display_mode_store::Store,
        path: std::path::PathBuf,
        retention_days: u32,
    ) {
        let mut store = SpeechLogStore {
            path,
            retention_days,
            pruned_at_unix_ms: 0,
        };
        let enabled = crate::speech_log::enabled(switch);
        if !enabled && let Err(error) = store.prune() {
            tracing::warn!(%error, "speech take log not pruned");
        }
        self.speech_log_store = Some(store);
        self.apply_speech_log(enabled);
    }

    fn apply_speech_log(&mut self, enabled: bool) {
        let open = self.speech_log.take().map(crate::speech_log::TakeLog::into_sink);
        drop(open);
        if !enabled {
            return;
        }
        let Some(store) = self.speech_log_store.as_mut() else {
            return;
        };
        let opened = store.prune().and_then(|first_take| {
            crate::modality_log::FileSink::open_private(
                store.path.clone(),
                crate::modality_log::FileSink::DEFAULT_CAP_BYTES,
            )
            .map(|sink| (sink, first_take))
        });
        match opened {
            Ok((sink, first_take)) => {
                self.speech_log = Some(crate::speech_log::TakeLog::new(sink, first_take));
            }
            Err(error) => tracing::warn!(%error, "speech take log not started"),
        }
    }

    /// Loads the local logging choice and starts recording when enabled.
    pub fn load_modality_log(&mut self, store: crate::display_mode_store::Store, path: std::path::PathBuf) {
        let enabled = crate::modality_log::enabled(&store);
        let otlp_endpoint = crate::modality_log::otlp::Endpoint::load(&store.sibling("otlp-endpoint"));
        self.modality_log_store = Some(ModalityLogStore {
            switch: store,
            path,
            otlp_endpoint,
            curl_available: None,
        });
        self.apply_modality_log(enabled);
    }

    fn choose_modality_log(&mut self, enabled: bool) {
        let result = self
            .modality_log_store
            .as_ref()
            .ok_or_else(|| std::io::Error::other("modality log settings unavailable"))
            .and_then(|config| config.switch.write(if enabled { "on" } else { "off" }));
        match result {
            Ok(()) => {
                self.apply_modality_log(enabled);
                self.apply_speech_log(enabled);
            }
            Err(error) => {
                tracing::warn!(%error, "modality log choice was not saved");
                self.show_notice("LOCAL ACTIVITY LOG WAS NOT SAVED");
            }
        }
    }

    fn start_otlp_exporter(&mut self) -> Option<crate::modality_log::otlp::Exporter> {
        let config = self.modality_log_store.as_mut()?;
        let endpoint = config.otlp_endpoint.as_ref()?.clone();
        let transport = crate::modality_log::otlp::CurlTransport::default();
        let available = *config.curl_available.get_or_insert_with(|| transport.available());
        if !available {
            return None;
        }
        match crate::modality_log::otlp::Exporter::spawn(
            endpoint,
            transport,
            crate::modality_log::otlp::Config::default(),
        ) {
            Ok(exporter) => Some(exporter),
            Err(error) => {
                tracing::warn!(%error, "otlp activity log export not started");
                None
            }
        }
    }

    fn apply_modality_log(&mut self, enabled: bool) {
        let stop_stamp = self.modality_stamp();
        drop(
            self.modality_log
                .take()
                .map(|log| log.stop_export_and_end(stop_stamp)),
        );
        if enabled && let Some(path) = self.modality_log_store.as_ref().map(|config| config.path.clone()) {
            match crate::modality_log::FileSink::open(path, crate::modality_log::FileSink::DEFAULT_CAP_BYTES)
            {
                Ok(sink) => {
                    let exporter = self.start_otlp_exporter();
                    let start_stamp = self.modality_stamp();
                    self.set_modality_log(crate::modality_log::Recorder::start_with_exporter(
                        sink,
                        start_stamp,
                        exporter,
                    ));
                }
                Err(error) => tracing::warn!(%error, "modality log not started"),
            }
        }
        let _rejection = self.dispatch(DispatchInput::ModalityLog(enabled));
    }

    /// Starts the modality log; every later action is recorded to it.
    pub fn set_modality_log(&mut self, recorder: crate::modality_log::SessionRecorder) {
        self.modality_log_otlp_dropped = recorder.otlp_dropped_counter();
        self.modality_log = Some(recorder);
    }

    /// Closes the modality log's session span, handing back its file.
    pub fn end_modality_log(&mut self) -> Option<crate::modality_log::FileSink> {
        self.close_held_phrase();
        let stamp = self.modality_stamp();
        self.modality_log.take().map(|log| log.end(stamp))
    }

    fn close_held_phrase(&mut self) {
        if self.speech_resolver_abandon().is_some() {
            self.dispatch.resume_resolved_speech(None);
            let _rejection = self.dispatch(DispatchInput::Tick {
                elapsed: core::time::Duration::ZERO,
            });
        }
    }

    #[must_use]
    pub fn modality_log_otlp_dropped(&self) -> u64 {
        self.modality_log_otlp_dropped
            .as_ref()
            .map_or(0, |count| count.load(core::sync::atomic::Ordering::Acquire))
    }

    fn modality_stamp(&self) -> crate::modality_log::Stamp {
        crate::modality_log::Stamp {
            elapsed: self.start_time.elapsed(),
            unix_ms: crate::modality_log::unix_ms_now(),
        }
    }

    fn surface_open(&self, surface: crate::modality_log::Surface) -> bool {
        use crate::modality_log::Surface;
        match surface {
            Surface::Launcher => self.dispatch.launcher().is_some(),
            Surface::SystemMenu => self.dispatch.core().menu().is_some(),
            Surface::Keyboard => self.dispatch.keyboard().is_open(),
            Surface::ChoiceList => {
                self.dispatch.launcher().is_none() && self.dispatch.choice_list().is_some()
            }
        }
    }

    fn note_press(&mut self, modality: crate::modality_log::Modality) {
        if self.modality_log.is_none() {
            return;
        }
        let stamp = self.modality_stamp();
        if let Some(log) = self.modality_log.as_mut() {
            log.press(modality, self.speech_context.as_deref(), stamp);
        }
    }

    /// Runs one input and records each surface it opened, credited to `modality`.
    fn recording_modality<R>(
        &mut self,
        modality: crate::modality_log::Modality,
        run: impl FnOnce(&mut Self) -> R,
    ) -> R {
        use crate::modality_log::Surface;
        if self.modality_log.is_none() {
            return run(self);
        }
        let before = Surface::ALL.map(|surface| self.surface_open(surface));
        let result = run(self);
        let after = Surface::ALL.map(|surface| self.surface_open(surface));
        let stamp = self.modality_stamp();
        if let Some(log) = self.modality_log.as_mut() {
            for ((surface, was_open), is_open) in Surface::ALL.into_iter().zip(before).zip(after) {
                if is_open && !was_open {
                    log.surface_opened(surface, modality, self.speech_context.as_deref(), stamp);
                }
            }
        }
        result
    }

    /// Installs the speech resolver; unmatched transcripts then wait for its answer.
    pub fn set_speech_resolver(&mut self, link: crate::speech::resolver_worker::Link) {
        self.speech_resolver = Some(link);
    }

    /// Whether an utterance is waiting for the resolver's answer.
    #[must_use]
    pub fn speech_resolver_waiting(&self) -> bool {
        self.speech_resolver
            .as_ref()
            .is_some_and(|link| link.pending.is_waiting())
    }

    /// Holds a transcript that matches nothing while the model answers off the loop.
    /// Returns whether it was held.
    fn hold_for_resolver(&mut self, event: &Event) -> bool {
        use crate::speech::resolver_worker::{Job, Waiting};
        let Event::Speech { text } = event else {
            return false;
        };
        if self.dispatch.keyboard().is_open() || self.dispatch.keyboard().password_field_active() {
            return false;
        }
        let Some(commands) = self.dispatch.unmatched_speech_commands(text.as_str()) else {
            return false;
        };
        let target = self.speech_context.clone();
        let Some(link) = self.speech_resolver.as_mut() else {
            return false;
        };
        if link.rerouting || !link.opt_in.enabled() {
            return false;
        }
        let transcript = text.as_str().to_owned();
        let (number, superseded) = link.pending.begin(Waiting {
            transcript: transcript.clone(),
            target,
            commands: commands.clone(),
        });
        let queued = link.worker.submit(Job {
            number,
            transcript,
            commands,
        });
        if let Some(older) = superseded {
            self.settle_turn(&older, None, tehuti_core::speech::resolver::Resolution::Dictate);
        }
        self.dispatch.claim_for_resolver(text);
        if !queued {
            tracing::warn!("speech resolver stopped; dictating as before");
            let held = self.speech_resolver_abandon();
            self.speech_resolver = None;
            if let Some(held) = held {
                self.settle_turn(&held, None, tehuti_core::speech::resolver::Resolution::Dictate);
            }
        }
        true
    }

    const fn set_rerouting(&mut self, rerouting: bool) {
        if let Some(link) = self.speech_resolver.as_mut() {
            link.rerouting = rerouting;
        }
    }

    /// Dictates the held utterance when the resolver has not answered within `limit`.
    pub fn abandon_stale_resolver(&mut self, now: std::time::Instant, limit: core::time::Duration) {
        let stale = self
            .speech_resolver
            .as_mut()
            .and_then(|link| link.pending.stale(now, limit));
        if let Some(held) = stale {
            tracing::warn!("speech resolver gave no answer in time; dictating as before");
            self.settle_turn(&held, None, tehuti_core::speech::resolver::Resolution::Dictate);
        }
    }

    /// Dictates the held utterance now, before a later event is routed behind it.
    fn flush_held_utterance(&mut self) {
        let held = self
            .speech_resolver
            .as_mut()
            .filter(|link| !link.rerouting)
            .and_then(|link| link.pending.abandon());
        if let Some(held) = held {
            self.settle_turn(&held, None, tehuti_core::speech::resolver::Resolution::Dictate);
        }
    }

    fn speech_resolver_abandon(&mut self) -> Option<crate::speech::resolver_worker::Waiting> {
        self.speech_resolver
            .as_mut()
            .and_then(|link| link.pending.abandon())
    }

    /// Takes the resolver's reply back on the loop. A reply for an utterance that a
    /// newer one superseded is dropped.
    pub fn resolver_replied(&mut self, reply: &crate::speech::resolver_worker::Reply) {
        use tehuti_core::speech::resolver::{Bands, resolve};
        let Some(waiting) = self
            .speech_resolver
            .as_mut()
            .and_then(|link| link.pending.finish(reply.number))
        else {
            tracing::debug!(number = reply.number, "late speech resolver reply dropped");
            return;
        };
        let resolution = resolve(
            &waiting.transcript,
            &waiting.commands,
            reply.answer.as_ref(),
            Bands::default(),
        );
        self.settle_turn(&waiting, reply.answer.as_ref(), resolution);
    }

    /// Logs the turn and routes what it became: a chosen command runs as if spoken;
    /// anything else is routed as the original transcript.
    fn settle_turn(
        &mut self,
        waiting: &crate::speech::resolver_worker::Waiting,
        answer: Option<&tehuti_core::speech::resolver::Answer>,
        resolution: tehuti_core::speech::resolver::Resolution,
    ) {
        use tehuti_core::speech::resolver::{Resolution, Turn};
        if let Some(log) = self.speech_resolver.as_ref().and_then(|link| link.log.as_ref())
            && let Err(error) = log.append(&Turn::new(&waiting.transcript, answer, &resolution), false)
        {
            tracing::warn!(%error, "speech turn log not written");
        }
        let text = if self.speech_context == waiting.target {
            let spoken = match resolution {
                Resolution::Run(command) => command,
                Resolution::Offer(_) | Resolution::Dictate => waiting.transcript.clone(),
            };
            tehuti_protocol::Text::new(spoken).ok()
        } else {
            tracing::warn!("focus moved while speech was held; the utterance is discarded");
            None
        };
        self.dispatch.resume_resolved_speech(text.as_ref());
        if let Some(text) = text {
            self.set_rerouting(true);
            self.handle(&Event::Speech { text });
            self.set_rerouting(false);
        }
    }

    /// The focused window retitled: a held utterance dictates first, still to this application.
    pub fn focused_title_changed(&mut self, app_id: Option<String>, title: String) {
        self.flush_held_utterance();
        self.speech_title.clone_from(&title);
        let _rejection = self.dispatch(DispatchInput::FocusTitle { app_id, title });
        self.refresh_speech_vocabulary();
    }

    /// Routes a typed phrase through the same event path as an admitted transcript.
    pub fn say(&mut self, text: tehuti_protocol::Text) {
        tracing::info!(bytes = text.as_str().len(), "speech transcript received");
        self.handle(&Event::Speech { text });
    }

    pub(crate) fn set_pad_overrides(&mut self, plugin: usize, overrides: Vec<tehuti_protocol::PadOverride>) {
        if let Some(plugins) = &mut self.plugins {
            plugins.set_pad_overrides(plugin, overrides);
        }
    }

    /// Whether the focused context presents the virtual pad now.
    #[must_use]
    pub fn virtual_pad(&self) -> bool {
        self.pad_passthrough() && self.dispatch.core().virtual_pad()
    }

    /// Forgets held physical buttons when the virtual pad starts.
    pub fn reset_virtual_pad(&mut self) {
        self.virtual_pad_buttons.clear();
        self.chord_buttons.clear();
        self.virtual_pad_talk.clear();
        if let Some(plugins) = &mut self.plugins {
            plugins.reset_pad();
        }
    }

    /// Whether Tehuti holds `button` from the virtual pad; reads only, so a new mirror can ask.
    #[must_use]
    pub fn virtual_pad_consumed(&self, button: tehuti_protocol::ButtonName) -> bool {
        let core = self.dispatch.core();
        self.settings().listening_pad().is_some()
            || (button == tehuti_protocol::ButtonName::Guide
                && core
                    .pad_button_owner(
                        &self.virtual_pad_buttons,
                        false,
                        button,
                        tehuti_core::ownership::Phase::Pressed,
                    )
                    .hides_from_pad(core.guide_forwarded()))
            || self.chord_buttons.contains(&button)
            || self.virtual_pad_talk.contains(&button)
            || self
                .plugins
                .as_ref()
                .is_some_and(|plugins| plugins.pad_consumed(button))
    }

    /// Applies push-to-talk and plugin overrides; true keeps the button from the virtual pad.
    pub fn virtual_pad_button(
        &mut self,
        button: tehuti_protocol::ButtonName,
        state: tehuti_protocol::ButtonState,
    ) -> bool {
        use tehuti_core::ownership::{Owner, Phase, Why};
        if self.settings().listening_pad().is_some() {
            return true;
        }
        if matches!(button, tehuti_protocol::ButtonName::PadCode(_)) {
            return self.dispatch.core().push_to_talk(button);
        }
        let push_to_talk = self.dispatch.core().talk_buttons().0.to_vec();
        let mut talk = self.virtual_pad_talk.contains(&button);
        let chorded = self.chord_buttons.contains(&button);
        let owner = match state {
            tehuti_protocol::ButtonState::Pressed => {
                if !self.virtual_pad_buttons.contains(&button) {
                    self.virtual_pad_buttons.push(button);
                }
                Some(self.dispatch.core().pad_button_owner(
                    &self.virtual_pad_buttons,
                    chorded,
                    button,
                    Phase::Pressed,
                ))
            }
            tehuti_protocol::ButtonState::Released => {
                self.virtual_pad_buttons.retain(|held| *held != button);
                self.virtual_pad_talk.retain(|held| *held != button);
                None
            }
        };
        // Talk loses to a higher layer, including Guide and the system menu.
        if let Some(Owner::Talk(_)) = owner {
            for member in &push_to_talk {
                if !self.virtual_pad_talk.contains(member) {
                    self.virtual_pad_talk.push(*member);
                }
            }
            talk = true;
        }
        let plugin = self
            .plugins
            .as_mut()
            .is_some_and(|plugins| plugins.pad_button(button, state, &push_to_talk));
        // Guide reaches the application only at the app level and only when the context forwards it.
        let guide_forwarded = self.dispatch.core().guide_forwarded();
        let local_guide = button == tehuti_protocol::ButtonName::Guide && !guide_forwarded;
        // Start pressed while Guide is held belongs to the escape chord in every mode, and so does its release.
        let chord_start = match owner {
            Some(Owner::Tehuti(Why::ChordStart | Why::GuideFaceChord)) => {
                if !chorded {
                    self.chord_buttons.push(button);
                }
                true
            }
            Some(_) => chorded,
            None => {
                self.chord_buttons.retain(|held| *held != button);
                chorded
            }
        };
        talk || plugin || local_guide || chord_start
    }

    pub(crate) fn plugin_exited(&mut self, plugin: usize) {
        let _rejection = self.dispatch(DispatchInput::PluginExited { plugin });
        self.refresh_speech_vocabulary();
    }

    pub(crate) fn supervise_plugins(&mut self) {
        let exited = self
            .plugins
            .as_mut()
            .map_or_else(Vec::new, crate::plugins::Plugins::supervise_and_reload);
        for plugin in exited {
            self.plugin_exited(plugin);
        }
        self.advance_time();
    }

    /// Supplies elapsed wall time to the pure core before input or replies.
    pub fn advance_time(&mut self) {
        let elapsed = self.read_clock();
        tracing::trace!(?elapsed, "dispatch tick");
        let _rejection = self.dispatch(DispatchInput::Tick { elapsed });
        self.open_waiting_guide();
        self.release_due_keys();
        self.keep_invitation();
        self.settle_restored_focus();
        self.poll_recording();
        self.stop_stale_captures();
        self.release_ready_buffers();
        if let Some((status, due)) = self.exit_hold
            && Instant::now() >= due
        {
            self.exit_hold = None;
            self.leave_session(status);
        }
    }

    /// Lets held commits through once their client buffers became ready.
    fn release_ready_buffers(&mut self) {
        let display = self.display.clone();
        for surface in self.waiting_buffers.take_ready(Instant::now()) {
            let Some(client) = smithay::reexports::wayland_server::Resource::client(&surface) else {
                continue;
            };
            let state = self.client_compositor_state(&client);
            state.blocker_cleared(self, &display);
        }
    }

    /// Weak handles to every held gate; test use, to check teardown dropped them.
    #[must_use]
    pub fn held_gate_probes(&self) -> Vec<std::sync::Weak<crate::buffer_gate::Gate>> {
        self.waiting_buffers.gate_probes()
    }

    /// Weak handles to the surfaces that hold a gate; test use.
    #[must_use]
    pub fn held_surfaces(&self) -> Vec<smithay::reexports::wayland_server::Weak<WlSurface>> {
        self.waiting_buffers.surfaces()
    }

    /// Names the compositor fields that still hold the surface with `id` strongly; test use.
    #[must_use]
    pub fn surface_holders(
        &self,
        surface_id: &smithay::reexports::wayland_server::backend::ObjectId,
    ) -> Vec<&'static str> {
        use smithay::reexports::wayland_server::Resource as _;
        let mut holders = Vec::new();
        if self
            .window_focus
            .as_ref()
            .is_some_and(|(held, _)| &held.id() == surface_id)
        {
            holders.push("window_focus");
        }
        if self.placement.windows().any(|window| {
            window
                .toplevel()
                .is_some_and(|top| &top.wl_surface().id() == surface_id)
        }) {
            holders.push("placement");
        }
        if self
            .keyboard
            .current_focus()
            .is_some_and(|held| &held.id() == surface_id)
        {
            holders.push("keyboard focus");
        }
        holders
    }

    /// Commits whose client buffer is still not ready.
    #[must_use]
    pub fn buffers_waiting(&self) -> usize {
        self.waiting_buffers.len()
    }

    /// Holds a commit until its dmabuf is ready; the surface keeps its last good buffer meanwhile.
    fn gate_buffer(&mut self, surface: &WlSurface) {
        use smithay::wayland::compositor::{BufferAssignment, SurfaceAttributes, add_blocker, with_states};
        let Some(dmabuf) = with_states(surface, |states| {
            let mut attributes = states.cached_state.get::<SurfaceAttributes>();
            match &attributes.pending().buffer {
                Some(BufferAssignment::NewBuffer(buffer)) => {
                    smithay::wayland::dmabuf::get_dmabuf(buffer).ok().cloned()
                }
                _ => None,
            }
        }) else {
            return;
        };
        let name = with_states(surface, |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                .and_then(|attributes| {
                    attributes
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .app_id
                        .clone()
                })
        })
        .unwrap_or_else(|| "unnamed client".to_owned());
        let gate = std::sync::Arc::new(crate::buffer_gate::Gate::new(
            crate::buffer_gate::planes_of(&dmabuf),
            name,
            Instant::now(),
        ));
        if gate.ready(Instant::now()) {
            return;
        }
        add_blocker(
            surface,
            crate::buffer_gate::BufferBlocker(std::sync::Arc::downgrade(&gate)),
        );
        self.waiting_buffers.hold(surface, gate);
    }

    pub fn pad_event(&mut self, key: String, event: Event) {
        if self
            .settings()
            .listening_pad()
            .is_some_and(|selected| selected != key)
        {
            return;
        }
        if !self.settings().input.controller_in_use(&key) {
            self.activate_controller(key);
        }
        self.controller_input(tehuti_core::controller::Input::Event(event));
    }

    pub fn controller_input(&mut self, input: tehuti_core::controller::Input) {
        use crate::modality_log::Modality;
        if let tehuti_core::controller::Input::Event(event @ Event::Button { name, state }) = &input {
            let listening = self.settings().listening_pad().is_some();
            let unused = matches!(name, tehuti_protocol::ButtonName::PadCode(_))
                && !self.dispatch.core().push_to_talk(*name);
            if listening || unused {
                if *state == tehuti_protocol::ButtonState::Released {
                    self.held_buttons.retain(|held| held != name);
                    let (session, _) = tehuti_core::controller::step(
                        core::mem::take(&mut self.controller_session),
                        tehuti_core::controller::Input::Event(event.clone()),
                    );
                    self.controller_session = session;
                }
                if listening {
                    let elapsed = self.read_clock();
                    let _rejection = self.dispatch(DispatchInput::Event {
                        event: event.clone(),
                        elapsed,
                    });
                }
                return;
            }
        }
        let modality = if self.dispatch.keyboard().is_open() {
            Modality::Osk
        } else {
            Modality::Pad
        };
        if let tehuti_core::controller::Input::Event(Event::Button {
            state: tehuti_protocol::ButtonState::Pressed,
            ..
        }) = &input
        {
            self.note_press(modality);
        }
        self.recording_modality(modality, |compositor| compositor.route_controller_input(input));
    }

    fn route_controller_input(&mut self, input: tehuti_core::controller::Input) {
        if matches!(input, tehuti_core::controller::Input::Disconnected) {
            let _rejection = self.dispatch(DispatchInput::ControllerDisconnected);
        }
        let (next, events) =
            tehuti_core::controller::step(core::mem::take(&mut self.controller_session), input);
        self.controller_session = next;
        for event in events {
            self.handle(&event);
        }
    }

    fn physical_pointer_enabled(&self) -> bool {
        self.mouse_mode
            || self
                .speech_context
                .as_deref()
                .and_then(|app_id| tehuti_core::own_context(self.contexts(), app_id, &self.speech_title))
                .is_some_and(tehuti_protocol::Context::physical_pointer)
    }

    #[expect(
        clippy::float_arithmetic,
        reason = "opacity follows a two second cosine pulse"
    )]
    pub(crate) fn mouse_notice_opacity(&self) -> f32 {
        let phase = (self.clock_elapsed().as_secs_f32() % 2.0) * core::f32::consts::PI;
        0.30_f32.mul_add(-phase.cos(), 0.55)
    }

    pub fn host_pointer_motion(&mut self, delta_x: f64, delta_y: f64) {
        if self.physical_pointer_enabled() && delta_x.is_finite() && delta_y.is_finite() {
            self.pointer_motion(delta_x, delta_y);
        }
    }

    pub fn host_pointer_scroll(&mut self, horizontal: f64, vertical: f64) {
        if self.physical_pointer_enabled() && horizontal.is_finite() && vertical.is_finite() {
            self.pointer_scroll(horizontal, vertical);
        }
    }

    #[expect(
        clippy::float_arithmetic,
        reason = "absolute device coordinates map to the output"
    )]
    pub fn host_pointer_absolute(&mut self, across: f64, down: f64) {
        if !self.physical_pointer_enabled() || !across.is_finite() || !down.is_finite() {
            return;
        }
        if let Some(output) = &self.output
            && let Some(geometry) = self.space.output_geometry(output)
        {
            let move_x = across
                .clamp(0.0, 1.0)
                .mul_add(f64::from(geometry.size.w), f64::from(geometry.loc.x))
                - self.pointer_location.x;
            let move_y = down
                .clamp(0.0, 1.0)
                .mul_add(f64::from(geometry.size.h), f64::from(geometry.loc.y))
                - self.pointer_location.y;
            self.host_pointer_motion(move_x, move_y);
        }
    }

    pub fn host_pointer_button(&mut self, button: tehuti_core::dispatch::PointerButton, pressed: bool) {
        use crate::modality_log::Modality;
        if self.physical_pointer_enabled() {
            if pressed {
                self.note_press(Modality::Pointer);
            }
            self.recording_modality(Modality::Pointer, |compositor| {
                compositor.pointer_click(button, pressed);
            });
        }
    }

    #[expect(
        clippy::float_arithmetic,
        reason = "Smithay pointer coordinates and axis values use floating point"
    )]
    fn pointer_motion(&mut self, x: f64, y: f64) {
        tracing::trace!(x, y, "mouse dispatch motion");
        self.pointer_location.x += x;
        self.pointer_location.y += y;
        self.move_pointer();
    }
    #[expect(
        clippy::float_arithmetic,
        reason = "Smithay pointer coordinates and axis values use floating point"
    )]
    fn pointer_scroll(&mut self, x: f64, y: f64) {
        use smithay::backend::input::{Axis, AxisSource};
        let at_pointer = self.mouse_mode || self.physical_pointer_enabled();
        if at_pointer {
            self.move_pointer();
        } else {
            let Some(surface) = self.keyboard.current_focus() else {
                return;
            };
            let Some(window) = self.window_for_root(&surface) else {
                return;
            };
            let geometry = window.geometry();
            if geometry.size.w <= 0 || geometry.size.h <= 0 {
                return;
            }
            let location = (
                f64::from(geometry.loc.x) + f64::from(geometry.size.w) / 2.0,
                f64::from(geometry.loc.y) + f64::from(geometry.size.h) / 2.0,
            )
                .into();
            let event = smithay::input::pointer::MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time: self.pointer_time(),
            };
            self.pointer
                .clone()
                .motion(self, Some((surface, (0.0, 0.0).into())), &event);
            self.pointer.clone().frame(self);
        }
        let frame = smithay::input::pointer::AxisFrame::new(self.pointer_time())
            .source(AxisSource::Continuous)
            .value(Axis::Horizontal, x)
            .value(Axis::Vertical, y);
        self.pointer.clone().axis(self, frame);
        self.pointer.clone().frame(self);
        if !at_pointer {
            self.move_pointer();
        }
    }
    fn pointer_click(&mut self, button: tehuti_core::dispatch::PointerButton, pressed: bool) {
        self.record_event(
            "pointer_click",
            &serde_json::json!({"button": format!("{button:?}"), "pressed": pressed}),
        );
        self.move_pointer();
        if pressed && let Some((window, _)) = self.space.element_under(self.pointer_location) {
            let key = window.toplevel().map(|toplevel| toplevel.wl_surface().clone());
            if let Some(key) = key
                && self.placement.window(&key).is_some()
            {
                if let Err(error) = self.placement.focus(&key) {
                    tracing::warn!(%error, "pointer focus failed");
                }
                self.place_layout();
            }
        }
        if pressed {
            self.note_client_press();
        }
        let event = smithay::input::pointer::ButtonEvent {
            serial: SERIAL_COUNTER.next_serial(),
            time: self.pointer_time(),
            button: match button {
                tehuti_core::dispatch::PointerButton::Left => 0x110,
                tehuti_core::dispatch::PointerButton::Middle => 0x112,
                tehuti_core::dispatch::PointerButton::Right => 0x111,
            },
            state: if pressed {
                smithay::backend::input::ButtonState::Pressed
            } else {
                smithay::backend::input::ButtonState::Released
            },
        };
        self.pointer.clone().button(self, &event);
        self.pointer.clone().frame(self);
    }
    #[must_use]
    pub fn pad_passthrough(&self) -> bool {
        self.dispatch.core().passthrough() && !self.dispatch.overlay_owns_pad()
    }

    pub fn set_volume_backend(&mut self, backend: crate::volume::Backend) {
        self.volume = Some(backend);
    }

    pub fn set_brightness_connector(&mut self, connector: String) {
        if self.brightness_connector.as_ref() != Some(&connector) {
            self.brightness_connector = Some(connector);
            self.corner.brightness.reset();
        }
    }

    pub fn set_brightness_backend(&mut self, backend: crate::brightness::Backend) {
        self.brightness = Some(backend);
    }

    #[must_use]
    pub const fn adjuster(&self) -> Option<&tehuti_core::adjuster::Gauge> {
        self.dispatch.adjuster()
    }

    #[must_use]
    pub fn focused_zoom_directions(&self) -> Option<(bool, bool)> {
        self.dispatch
            .core()
            .focused_zoom()
            .map(|zoom| (zoom.zoom_in.is_some(), zoom.zoom_out.is_some()))
    }

    pub fn sample_sticks(&mut self, sticks: tehuti_core::dispatch::Sticks) {
        let _rejection = self.dispatch(DispatchInput::Sticks(sticks));
    }

    #[must_use]
    pub fn cursor_location(&self) -> Option<(f64, f64)> {
        (self.mouse_mode || self.physical_pointer_enabled())
            .then_some((self.pointer_location.x, self.pointer_location.y))
    }

    /// Where to draw the cursor on `output`, in its physical pixels.
    #[must_use]
    pub fn cursor_on(
        &self,
        output: &smithay::output::Output,
    ) -> Option<smithay::utils::Point<f64, smithay::utils::Physical>> {
        let scale = output.current_scale().fractional_scale();
        (self.mouse_mode || self.physical_pointer_enabled()).then(|| self.pointer_location.to_physical(scale))
    }

    fn pointer_time(&self) -> u32 {
        u32::try_from(self.clock_elapsed().as_millis()).unwrap_or(u32::MAX)
    }

    #[expect(
        clippy::float_arithmetic,
        reason = "Smithay surface hit testing uses floating point coordinates"
    )]
    fn move_pointer(&mut self) {
        if let Some(output) = &self.output
            && let Some(geometry) = self.space.output_geometry(output)
            && geometry.size.w > 0
            && geometry.size.h > 0
        {
            self.pointer_location.x = self.pointer_location.x.clamp(
                f64::from(geometry.loc.x),
                f64::from(geometry.loc.x.saturating_add(geometry.size.w).saturating_sub(1)),
            );
            self.pointer_location.y = self.pointer_location.y.clamp(
                f64::from(geometry.loc.y),
                f64::from(geometry.loc.y.saturating_add(geometry.size.h).saturating_sub(1)),
            );
        }
        let focus = self
            .space
            .element_under(self.pointer_location)
            .and_then(|(window, location)| {
                window
                    .surface_under(
                        (
                            self.pointer_location.x - f64::from(location.x),
                            self.pointer_location.y - f64::from(location.y),
                        ),
                        smithay::desktop::WindowSurfaceType::ALL,
                    )
                    .map(|(surface, offset)| {
                        (
                            surface,
                            (
                                f64::from(location.x.saturating_add(offset.x)),
                                f64::from(location.y.saturating_add(offset.y)),
                            )
                                .into(),
                        )
                    })
            });
        let event = smithay::input::pointer::MotionEvent {
            location: self.pointer_location,
            serial: SERIAL_COUNTER.next_serial(),
            time: self.pointer_time(),
        };
        self.pointer.clone().motion(self, focus, &event);
        self.pointer.clone().frame(self);
    }

    /// Uses an injected monotonic clock for event timing.
    pub fn set_clock(&mut self, clock: std::rc::Rc<dyn Fn() -> Instant>) {
        self.previous_tick = clock();
        self.start_time = self.previous_tick;
        self.injected_clock = Some(InjectedClock(clock));
    }

    /// Reads the clock once and returns the time since the previous read.
    fn read_clock(&mut self) -> core::time::Duration {
        if !matches!(self.driver_clock, crate::driver::Clock::Live) {
            return core::time::Duration::ZERO;
        }
        let now = self.clock_now();
        let elapsed = now.saturating_duration_since(self.previous_tick);
        self.previous_tick = now;
        elapsed
    }

    /// Sets how much the recording timeline writes; `info` leaves out per-frame events.
    pub const fn set_timeline_level(&mut self, level: crate::timeline_level::TimelineLevel) {
        self.timeline_level = level;
    }

    /// Logs one button press or release at debug level: which pad, which button, and who took it.
    fn log_button(&self, name: tehuti_protocol::ButtonName, state: tehuti_protocol::ButtonState) {
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }
        let in_context = self
            .speech_context
            .as_deref()
            .and_then(|app_id| tehuti_core::own_context(self.contexts(), app_id, &self.speech_title))
            .is_some_and(|context| context.mapped_buttons().any(|mapped| mapped == name));
        let taken_by = if self
            .plugins
            .as_ref()
            .is_some_and(|plugins| plugins.pad_consumed(name))
        {
            "plugin"
        } else if self.virtual_pad_consumed(name) {
            "virtual pad"
        } else if in_context {
            "context"
        } else {
            "core"
        };
        let controller = self
            .settings()
            .input
            .active_controller
            .as_deref()
            .unwrap_or("none");
        tracing::debug!(controller, button = ?name, ?state, taken_by, "controller button");
    }

    /// Runs one event through the core dispatch step and carries out its effects.
    pub fn handle(&mut self, event: &Event) {
        if self.settings().test_speech.is_some() && matches!(event, Event::Speech { .. }) {
            return;
        }
        if self.settings().listening_pad().is_some() && matches!(event, Event::Button { .. }) {
            return;
        }
        self.settle_restored_focus();
        self.prepare_button_event(event);
        if self.settings().test_speech.is_none()
            && matches!(
                event,
                Event::Button {
                    name: tehuti_protocol::ButtonName::East,
                    state: tehuti_protocol::ButtonState::Pressed,
                    ..
                }
            )
            && self.recording_failure.take().is_some()
        {
            return;
        }
        if matches!(event, Event::Speech { .. }) {
            self.sync_adjusters();
        }
        if self.hold_for_resolver(event) {
            return;
        }
        let since_tick = if matches!(event, Event::Focus { .. }) {
            core::time::Duration::ZERO
        } else {
            self.read_clock()
        };
        let input = if let Event::Tick { elapsed } = event {
            DispatchInput::Tick { elapsed: *elapsed }
        } else {
            DispatchInput::Event {
                event: event.clone(),
                elapsed: since_tick,
            }
        };
        let _rejection = self.dispatch(input);
        self.after_event(event);
        self.record_screen();
    }

    fn settle_restored_focus(&mut self) {
        if let SessionRestore::Running(placements) = &mut self.session_restore {
            self.placement.guard_restored_focus(placements);
            if self.restore_prior_focus() {
                self.place_layout();
            }
        }
    }

    fn prepare_button_event(&mut self, event: &Event) {
        if let Event::Button { name, state } = event {
            self.log_button(*name, *state);
            if self.settings().test_speech.is_some() {
                return;
            }
            self.note_speech_button(*name, *state);
            if *state == tehuti_protocol::ButtonState::Pressed
                && matches!(
                    name,
                    tehuti_protocol::ButtonName::South
                        | tehuti_protocol::ButtonName::East
                        | tehuti_protocol::ButtonName::West
                        | tehuti_protocol::ButtonName::North
                )
                && self.pad_passthrough()
                && !self.held_buttons.contains(&tehuti_protocol::ButtonName::Guide)
            {
                self.note_client_press();
            }
            // The menu opens a moment after Guide goes down; look for holders once, now.
            if *name == tehuti_protocol::ButtonName::Guide && *state == tehuti_protocol::ButtonState::Pressed
            {
                self.scan_display_holders();
            }
        }
    }

    fn after_event(&mut self, event: &Event) {
        if let Event::Focus { app_id, title } = event {
            if self.speech_context != *app_id {
                tracing::info!(?app_id, "focused application changed");
            }
            self.speech_context.clone_from(app_id);
            self.speech_title.clone_from(title);
            self.refresh_speech_vocabulary();
        }
        self.keep_invitation();
    }

    /// Shows the session-start invitation whenever nothing is open; the session enables it.
    pub const fn enable_invitation(&mut self) {
        self.launcher.enable_invitation();
    }

    /// With nothing open, the invitation is the first thing on screen; a window closes it.
    fn keep_invitation(&mut self) {
        match self.launcher.invitation(
            !self.placement.is_empty() || self.speech_context.is_some(),
            self.choice_list().is_some()
                || self.dispatch.keyboard().is_open()
                || self.dispatch.overlay_owns_pad(),
            Instant::now(),
        ) {
            crate::launcher::InvitationView::Hidden => return,
            crate::launcher::InvitationView::Close => {
                let _rejection = self.dispatch(DispatchInput::CloseInvitation);
                return;
            }
            crate::launcher::InvitationView::Show => {}
        }
        let button = (!self.controller_names.is_empty()).then(|| match self.pad_family() {
            tehuti_core::pad::PadFamily::Letters => "Share",
            tehuti_core::pad::PadFamily::Symbols => "Create",
            tehuti_core::pad::PadFamily::Nintendo => "Capture",
            tehuti_core::pad::PadFamily::Remote | tehuti_core::pad::PadFamily::RemotePaired => "+",
        });
        let invitation = tehuti_core::launcher::Launcher::invitation(button);
        let _rejection = self.dispatch(DispatchInput::Launcher(Box::new(invitation)));
    }

    fn sync_adjusters(&mut self) {
        let registrations = self
            .plugins
            .as_ref()
            .map_or_else(Vec::new, crate::plugins::Plugins::adjusters);
        let _rejection = self.dispatch(DispatchInput::Adjusters(registrations));
    }

    /// Feeds one input and every reply it asks for until its frame finishes.
    pub(crate) fn dispatch(&mut self, input: DispatchInput) -> Option<tehuti_core::plugin::Rejection> {
        if !matches!(
            input,
            DispatchInput::Tick { .. }
                | DispatchInput::Sticks(_)
                | DispatchInput::Speech(_)
                | DispatchInput::Adjusters(_)
        ) {
            self.flush_held_utterance();
        }
        self.record_dispatch_input(&input);
        self.observe_control_input(&input);
        let elapsed = dispatch_elapsed(&input);
        self.advance_clocks(elapsed);
        let level = self.dispatch.core().level();
        let depth = self.dispatch.busy();
        let mut input = input;
        let mut rejection = None;
        loop {
            let previous = self
                .dispatch
                .keyboard()
                .application_anchor()
                .map(|anchor| (self.dispatch.keyboard().caret(), anchor));
            self.dispatch.set_recording(self.recording_active());
            let (next, effects) = tehuti_core::dispatch::step(core::mem::take(&mut self.dispatch), input);
            self.dispatch = next;
            self.sync_speech_test();
            self.finish_control_keyboard();
            if let Some(previous) = previous {
                self.sync_keyboard_edit(previous);
            }
            let mut reply = DispatchInput::Resume;
            for effect in effects {
                if let DispatchEffect::PluginRejected(rejected) = effect {
                    rejection = Some(rejected);
                } else if let Some(answer) = self.run_effect(effect) {
                    reply = answer;
                }
            }
            if self.dispatch.busy() <= depth {
                self.finish_dispatch_view(level);
                return rejection;
            }
            input = reply;
        }
    }

    fn record_dispatch_input(&mut self, input: &DispatchInput) {
        if self.settings().test_speech.is_some() && matches!(input, DispatchInput::Speech(_)) {
            return;
        }
        if let DispatchInput::Sticks(sticks) = input {
            let now = [sticks.left.0, sticks.left.1, sticks.right.0, sticks.right.1];
            if self.timeline_level.keeps_sticks(self.last_kept_sticks, now) {
                self.last_kept_sticks = Some(now);
                self.record_sample("input", "sticks", sticks);
            }
        } else if matches!(input, DispatchInput::CloseInvitation) {
            let repeat = self.close_invitation_written == crate::timeline_level::CloseWritten::Yes
                && self.timeline_level == crate::timeline_level::TimelineLevel::Info;
            if !repeat {
                self.record_debug("input", input);
            }
            self.close_invitation_written = crate::timeline_level::CloseWritten::Yes;
        } else if !matches!(input, DispatchInput::Tick { .. }) {
            self.close_invitation_written = crate::timeline_level::CloseWritten::Not;
            self.record_debug("input", input);
        }
    }

    fn sync_speech_test(&mut self) {
        let page = self.dispatch.settings().test_speech.as_ref();
        self.testing.prepare(page);
        if self.testing.trial.is_none()
            && let Some(page) = page
            && let Some(input) = &page.result
        {
            self.testing.trial = Some(self.testing.judge(self, page, input));
        }
    }

    fn finish_dispatch_view(&mut self, previous: tehuti_core::Level) {
        self.update_closing();
        let level = self.dispatch.core().level();
        if previous != level {
            self.dim_elapsed = core::time::Duration::ZERO;
            let stamp = self.modality_stamp();
            if let Some(log) = &mut self.modality_log {
                log.level_changed(level, stamp);
            }
        }
        self.update_window_dimming();
        self.reserve_keyboard_height();
        self.record_screen();
    }

    pub(crate) fn set_keyboard_surrounding(&mut self, surrounding: Option<(String, usize, usize)>) {
        self.dispatch.set_keyboard_surrounding(surrounding);
    }

    pub(crate) const fn set_text_field_lines(&mut self, lines: tehuti_core::dictation::FieldLines) {
        self.dispatch.set_text_field_lines(lines);
    }

    fn sync_keyboard_edit(&mut self, previous: (usize, usize)) {
        use tehuti_core::keyboard::{Chord, ChordKey, Modifiers};
        let edits = self.dispatch.take_keyboard_edits();
        let edited = !edits.is_empty();
        let mut position = previous.0;
        for edit in edits {
            self.text_input.edit_keyboard(&edit);
            position = edit.caret;
        }
        let current = self.dispatch.keyboard();
        if !current.synced() || !current.is_open() {
            return;
        }
        let selection = previous.0.min(previous.1)..previous.0.max(previous.1);
        let target = current.caret();
        let key = if target < position {
            tehuti_protocol::KeyName::Left
        } else {
            tehuti_protocol::KeyName::Right
        };
        if !edited && previous.0 == target {
            return;
        }
        if !edited && !selection.is_empty() {
            position = if target < position {
                selection.start
            } else {
                selection.end
            };
            self.tap_chord(Chord {
                key: ChordKey::Named(key),
                modifiers: Modifiers::default(),
            });
        }
        let count = self
            .dispatch
            .keyboard()
            .draft()
            .get(target.min(position)..target.max(position))
            .map_or(0, |text| text.chars().count());
        self.dispatch.keyboard_edit_applied();
        for _ in 0..count {
            self.tap_chord(Chord {
                key: ChordKey::Named(key),
                modifiers: Modifiers::default(),
            });
        }
    }

    #[expect(
        clippy::float_arithmetic,
        reason = "linear colour fade over validated duration"
    )]
    fn update_window_dimming(&self) {
        let (enabled, strength, duration) = self.dispatch.core().dim_config();
        for output in self.space.outputs() {
            let Some(area) = self.space.output_geometry(output) else {
                continue;
            };
            let visible = self
                .space
                .elements()
                .filter(|window| {
                    window.mapped()
                        && self
                            .space
                            .element_bbox(window)
                            .is_some_and(|bounds| bounds.overlaps(area))
                })
                .collect::<Vec<_>>();
            let progress = if duration.is_zero() {
                1.0
            } else {
                (self.dim_elapsed.as_secs_f32() / duration.as_secs_f32()).min(1.0)
            };
            for window in &visible {
                let focused = window
                    .toplevel()
                    .is_some_and(|toplevel| self.placement.focused() == Some(toplevel.wl_surface()));
                let brightness = if enabled
                    && self.dispatch.core().level() == tehuti_core::Level::App
                    && visible.len() > 1
                    && !focused
                {
                    dimmed_brightness(strength, progress)
                } else {
                    1.0
                };
                window.set_brightness(brightness);
            }
        }
    }

    /// Resizes tiled windows when the on-screen keyboard opens or closes.
    fn reserve_keyboard_height(&mut self) {
        let keyboard = self.dispatch.keyboard();
        let height = if keyboard.is_open() {
            crate::osk::logical_height(keyboard)
        } else {
            0
        };
        if height != self.keyboard_reserved {
            self.keyboard_reserved = height;
            self.fill_output();
        }
    }

    /// The on-screen keyboard, for drawing it.
    #[must_use]
    pub const fn on_screen_keyboard(&self) -> &tehuti_core::keyboard::Keyboard {
        self.dispatch.keyboard()
    }

    pub(crate) fn launcher_icons(&self) -> Vec<String> {
        let Some(launcher) = self.dispatch.launcher() else {
            return Vec::new();
        };
        (0..launcher.list().slots().candidates.len())
            .map(|index| {
                launcher
                    .candidate_destination(index)
                    .and_then(|index| self.launcher.route(index))
                    .and_then(|route| route.steps.first())
                    .map_or_default(|step| step.icon.clone())
            })
            .collect()
    }

    /// Sends a start or stop to the speech sidecar; `false` when it fails.
    fn send_speech_command(&mut self, command: &tehuti_core::speech::SpeechEffect) -> bool {
        if let Some(page) = &self.dispatch.settings().test_speech {
            if self.speech_process.is_none() && matches!(self.driver_clock, crate::driver::Clock::Live) {
                return false;
            }
            let prompt = crate::speech_vocabulary::prompt(
                self.contexts(),
                self.speech_context.as_deref(),
                &self.speech_title,
            );
            let Some(duration) = self
                .testing
                .send(self.speech_process.as_mut(), page, command, &prompt)
            else {
                return false;
            };
            self.dispatch.set_sample_duration(duration);
            return true;
        }
        match command {
            tehuti_core::speech::SpeechEffect::Start { session } => {
                tracing::info!(session, "speech session started");
                if let Some(plugins) = self.plugins.as_mut() {
                    plugins.begin_utterance();
                }
            }
            tehuti_core::speech::SpeechEffect::Stop { session, transcribe } => {
                tracing::info!(session, transcribe, "speech session stopped");
                if *transcribe {
                    self.note_speech_stop();
                }
            }
            tehuti_core::speech::SpeechEffect::Speech { .. }
            | tehuti_core::speech::SpeechEffect::Interim { .. }
            | tehuti_core::speech::SpeechEffect::Failed { .. } => {}
        }
        let language = self
            .speech_context
            .as_deref()
            .zip(self.plugins.as_ref())
            .and_then(|(app_id, plugins)| plugins.speech_language(app_id));
        let prompt = crate::speech_vocabulary::prompt(
            self.contexts(),
            self.speech_context.as_deref(),
            &self.speech_title,
        );
        let verbs = self
            .plugins
            .as_ref()
            .map_or_else(Vec::new, crate::plugins::Plugins::speech_verbs);
        self.speech_process.as_mut().is_none_or(|process| {
            process
                .send_with_verbs(command, &prompt, language.as_deref(), &verbs)
                .inspect_err(|error| tracing::warn!(%error, "speech command failed"))
                .is_ok()
        })
    }

    #[must_use]
    pub fn settings_buffer(
        &self,
        size: (i32, i32),
    ) -> Option<smithay::backend::renderer::element::memory::MemoryRenderBuffer> {
        let test = self.speech_screen();
        self.settings_display.artwork.borrow_mut().with_test(
            self.settings(),
            &crate::speech::speech_label(self.speech_process.as_ref()),
            self.speech_process
                .as_ref()
                .and_then(crate::speech::SpeechProcess::device)
                .is_some_and(|device| device.cpu_forced),
            size,
            test,
        )
    }

    pub fn open_choice_list(&mut self, slots: tehuti_core::choice_list::Slots) {
        let _rejection = self.dispatch(DispatchInput::ChoiceList(slots));
    }

    /// Opens the shared choice overlay; read its answer from [`Self::choice`].
    pub fn open_choice(&mut self, choice: tehuti_core::choice::Choice) {
        let _rejection = self.dispatch(DispatchInput::Choice(Box::new(choice)));
    }

    #[must_use]
    pub fn guide_preview(&self) -> Option<tehuti_core::guide_preview::ChordSet> {
        self.dispatch.core().guide_preview()
    }

    #[must_use]
    pub const fn choice(&self) -> Option<&tehuti_core::choice::Open> {
        self.dispatch.choice()
    }

    #[must_use]
    pub fn choice_list(&self) -> Option<&tehuti_core::choice_list::List> {
        self.dispatch.choice_list()
    }

    #[must_use]
    pub const fn pad_family(&self) -> tehuti_core::pad::PadFamily {
        self.dispatch.core().pad_family()
    }

    pub fn change_display_scale(&mut self, scale: core::num::NonZeroU32) {
        let Ok(scale) = i32::try_from(scale.get()) else {
            return;
        };
        let Some(output) = self.output.clone() else { return };
        let Some(mode) = output.current_mode() else { return };
        crate::scale::apply(&output, mode, scale);
        self.fill_output();
    }

    fn persist_display_scale(&mut self, scale: core::num::NonZeroU32) {
        self.change_display_scale(scale);
        let Ok(scale) = i32::try_from(scale.get()) else {
            return;
        };
        let result = crate::display_mode_store::Store::from_env().and_then(|store| store.write_scale(scale));
        if let Err(error) = result {
            tracing::warn!(%error, "display scale persistence failed");
            self.show_notice("scale not saved");
        }
    }

    pub fn load_bar_font(&mut self, store: crate::display_mode_store::Store) {
        match store.read() {
            Ok(value) => {
                let font = match value.as_deref() {
                    None | Some("Liberation Mono") => tehuti_core::bar::Font::LiberationMono,
                    Some("Bitmap") => tehuti_core::bar::Font::Bitmap,
                    Some(_) => {
                        tracing::warn!("invalid saved bar font; using Liberation Mono");
                        tehuti_core::bar::Font::LiberationMono
                    }
                };
                let _rejection = self.dispatch(DispatchInput::BarFont(font));
            }
            Err(error) => tracing::warn!(%error, "bar font could not be read"),
        }
        self.bar_font_store = Some(store);
    }

    /// Restores the saved controller and microphone and saves later choices to `store`.
    pub fn load_input_choices(&mut self, store: crate::input_choice_store::Store) {
        let controller = store.controller().unwrap_or_else(|error| {
            tracing::warn!(%error, "saved controller unreadable; using every pad");
            tehuti_core::dispatch::ControllerChoice::Auto
        });
        let microphone = store.microphone().unwrap_or_else(|error| {
            tracing::warn!(%error, "saved microphone unreadable; using every microphone");
            tehuti_core::dispatch::MicrophoneChoice::All
        });
        let disabled_controllers = store.disabled_controllers().unwrap_or_else(|error| {
            tracing::warn!(%error, "disabled controllers unreadable; using every pad");
            Vec::new()
        });
        self.disabled_controllers.clone_from(&disabled_controllers);
        let disabled_microphones = store.disabled_microphones().unwrap_or_else(|error| {
            tracing::warn!(%error, "disabled microphones unreadable; using every microphone");
            Vec::new()
        });
        let bindings = store.controller_bindings().unwrap_or_else(|error| {
            tracing::warn!(%error, "controller bindings unreadable; using context defaults");
            std::collections::BTreeMap::new()
        });
        let _bindings_rejection = self.dispatch(DispatchInput::ControllerBindings(bindings));
        let pressed = store.pressed_buttons().unwrap_or_else(|error| {
            tracing::warn!(%error, "saved button presses unreadable");
            std::collections::BTreeMap::new()
        });
        let _pressed_rejection = self.dispatch(DispatchInput::PressedButtons(pressed));
        let deadzones = store.controller_deadzones().unwrap_or_else(|error| {
            tracing::warn!(%error, "controller deadzones unreadable; using the default");
            std::collections::BTreeMap::new()
        });
        let rests = store.controller_recentres().unwrap_or_else(|error| {
            tracing::warn!(%error, "controller rests unreadable; using the middle");
            std::collections::BTreeMap::new()
        });
        let _rests_rejection = self.dispatch(DispatchInput::ControllerRecentres(rests));
        let _deadzones_rejection = self.dispatch(DispatchInput::ControllerDeadzones(deadzones));
        self.restore_update_channel(&store);
        let speech_engine = store.speech_engine();
        if speech_engine != self.settings().input.speech_engine {
            self.switch_speech_engine(speech_engine);
        }
        let _routing_rejection = self.dispatch(DispatchInput::SpeechRouting {
            location: store.speech_location(),
            remote_languages: store.remote_languages(),
        });
        self.input_choices = Some(store);
        self.reload_corner();
        let _rejection = self.dispatch(DispatchInput::InputChoices {
            controller,
            microphone,
            speech_engine,
            disabled_controllers,
            disabled_microphones,
        });
    }

    fn restore_update_channel(&mut self, store: &crate::input_choice_store::Store) {
        match store.update_channel() {
            Ok(Some(channel)) => {
                self.saved_update_channel = Some(channel);
                let _channel_rejection = self.dispatch(DispatchInput::UpdateChannel(channel));
                if let Some(manager) = self.update_manager.as_mut() {
                    let _changed = manager.switch_channel(channel);
                }
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, "saved update channel unreadable; using the default"),
        }
    }

    /// Records the connected pad names; the settings view lists them.
    pub fn configure_controllers(&mut self, controllers: Vec<tehuti_core::dispatch::ControllerInfo>) {
        if controllers == self.settings().input.controllers {
            return;
        }
        let names: Vec<_> = controllers
            .iter()
            .map(|controller| controller.name.clone())
            .collect();
        self.controller_names = names;
        let _rejection = self.dispatch(DispatchInput::Controllers(controllers));
    }

    /// Whether input from the pad with this stable key drives Tehuti: every pad that is not turned off.
    #[must_use]
    pub fn controller_chosen(&self, key: &str) -> bool {
        if let Some(listening) = self.settings().listening_pad() {
            return listening == key;
        }
        !self.disabled_controllers.iter().any(|disabled| disabled == key)
    }

    /// The stick deadzone of the pad with this stable key, in thousandths of full travel.
    #[must_use]
    pub fn controller_deadzone(&self, key: &str) -> u16 {
        self.settings().input.deadzone(key)
    }

    /// The pads the user asked to recentre since the last call.
    pub fn take_recentre_requests(&mut self) -> Vec<String> {
        core::mem::take(&mut self.recentre_requests)
    }

    /// Where the sticks of the pad with this stable key rest, in thousandths of half travel.
    #[must_use]
    pub fn controller_recentre(&self, key: &str) -> [i16; 4] {
        self.settings()
            .input
            .controller_recentres
            .get(key)
            .copied()
            .unwrap_or_default()
    }

    /// Keeps a measured rest for the pad and saves it.
    pub fn store_recentre(&mut self, key: String, rest: [i16; 4]) {
        let mut rests = self.settings().input.controller_recentres.clone();
        let _previous = rests.insert(key, rest);
        self.save_input_choice(|store| store.set_controller_recentres(&rests));
        let _rejection = self.dispatch(DispatchInput::ControllerRecentres(rests));
    }

    pub fn activate_controller(&mut self, name: String) {
        let _rejection = self.dispatch(DispatchInput::ActiveController(name));
    }

    fn choose_controller(&mut self, choice: &tehuti_core::dispatch::ControllerChoice, persist: bool) {
        tracing::info!(?choice, persist, "controller choice");
        if persist {
            self.save_input_choice(|store| store.set_controller(choice));
        }
    }

    fn choose_microphone(&mut self, choice: &tehuti_core::dispatch::MicrophoneChoice) {
        tracing::info!(?choice, "microphone choice");
        self.save_input_choice(|store| store.set_microphone(choice));
    }

    fn choose_speech_engine(&mut self, engine: tehuti_core::dispatch::SpeechEngine) {
        self.save_input_choice(|store| store.set_speech_engine(engine));
        self.switch_speech_engine(engine);
    }

    fn switch_speech_engine(&mut self, engine: tehuti_core::dispatch::SpeechEngine) {
        if self.speech_process.is_some() {
            self.speech_input(tehuti_core::speech::SpeechInput::Unavailable);
            if let Some(process) = &mut self.speech_process {
                process.set_engine(engine);
            }
        }
    }

    fn save_input_choice(
        &mut self,
        result: impl FnOnce(&crate::input_choice_store::Store) -> std::io::Result<()>,
    ) {
        if let Some(Err(error)) = self.input_choices.as_ref().map(result) {
            tracing::warn!(%error, "input choice persistence failed");
            self.show_notice("CHOICE NOT SAVED");
        }
    }

    fn poll_remote_hosts(&mut self) {
        let Some(listing) = &self.remote_host_listing else {
            return;
        };
        match listing.try_recv() {
            Ok(Ok(hosts)) => {
                self.remote_host_listing = None;
                let _hosts_rejection = self.dispatch(DispatchInput::RemoteHosts(hosts));
            }
            Ok(Err(error)) => {
                self.remote_host_listing = None;
                if error.kind() == std::io::ErrorKind::NotFound {
                    tracing::info!(%error, "install tailscale to get suggestions for remote hosts");
                } else {
                    crate::outside::notice(error.to_string());
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.remote_host_listing = None,
        }
    }

    fn poll_microphones(&mut self) {
        let Some(listing) = &self.microphone_listing else {
            return;
        };
        match listing.try_recv() {
            Ok(Ok(microphones)) => {
                self.microphone_listing = None;
                let _rejection = self.dispatch(DispatchInput::Microphones(microphones));
            }
            Ok(Err(error)) => {
                self.microphone_listing = None;
                self.show_notice(&error.to_string());
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.microphone_listing = None,
        }
    }

    /// Fills the Display or Input page with invented hardware for the visual run.
    ///
    /// # Errors
    /// Names the fixture when it is not known.
    pub fn show_fixture(&mut self, name: &str) -> Result<(), String> {
        let fixture = crate::driver::Fixture::parse(name, None)?;
        self.apply_fixture(fixture);
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "each fixture lists its invented hardware inline"
    )]
    pub fn apply_fixture(&mut self, fixture: crate::driver::Fixture) {
        use crate::driver::Fixture;
        use tehuti_core::dispatch::Origin;
        let pad = |label: &str, key: &str, origin| tehuti_core::dispatch::ControllerInfo {
            controls: None,
            origin,
            name: label.to_owned(),
            key: key.to_owned(),
            label: format!(
                "{} #{}",
                label.to_uppercase(),
                key.rsplit('-').next().unwrap_or("1")
            ),
        };
        let mic = |node: &str, description: &str| tehuti_core::dispatch::Microphone {
            name: node.to_owned(),
            description: description.to_owned(),
            relay: None,
        };
        match fixture {
            Fixture::SpeechPass => self.speech_fixture("screenshot", false),
            Fixture::SpeechFailure => self.speech_fixture("pop the hood", false),
            Fixture::SpeechFallback => self.speech_fixture("screenshot", true),
            Fixture::Display => {
                let modes = [
                    "1920x1080@60",
                    "1920x1080@144",
                    "2560x1080@60",
                    "2560x1080@120",
                    "1280x1024@60",
                    "1280x1024@75",
                ];
                self.configure_display_modes(modes.map(str::to_owned).to_vec(), 0);
            }
            Fixture::Input => {
                // The real listing must not answer over the invented sources.
                self.microphone_listing = None;
                self.configure_controllers(vec![
                    pad("Xbox Wireless Controller", "xbox-1", Origin::Usb),
                    pad("Switch Joy-Con", "switch-2", Origin::Bluetooth),
                    pad("USB Gamepad", "generic-3", Origin::Dongle),
                    pad("DualSense Wireless Controller", "dualsense-4", Origin::Streamed),
                    pad("Xbox Wireless Controller", "xbox-5", Origin::VirtualOther),
                    pad("Xbox Wireless Controller", "xbox-6", Origin::Tehuti),
                    pad("Generic Pad", "generic-7", Origin::Unknown),
                ]);
                let _rejection = self.dispatch(DispatchInput::Microphones(vec![
                    mic("bluez_input.headset", "Arctis Headset"),
                    mic("alsa_input.usb-desk", "USB Desk Microphone"),
                    mic("alsa_input.pci-analog", "Built-in Analog Stereo"),
                    mic("rtp-source", "Network RTP Stream"),
                    mic("phone-mic", "Phone Microphone"),
                    mic("alsa_output.analog.monitor", "Monitor of Built-in Speakers"),
                    tehuti_core::dispatch::Microphone {
                        relay: Some(tehuti_core::dispatch::RelayState::Connected),
                        ..mic("audiorelay-virtual-mic", "Phone One")
                    },
                    tehuti_core::dispatch::Microphone {
                        relay: Some(tehuti_core::dispatch::RelayState::Waiting),
                        ..mic("audiorelay-virtual-mic-2", "Phone Two")
                    },
                ]));
                self.remote_host_listing = None;
                let _routing_rejection = self.dispatch(DispatchInput::SpeechRouting {
                    location: tehuti_core::dispatch::SpeechLocation::Remote,
                    remote_languages: vec!["no".to_owned()],
                });
                let _hosts_rejection = self.dispatch(DispatchInput::RemoteHosts(vec![
                    "desk-pc".to_owned(),
                    "laptop.tail1234.ts.net".to_owned(),
                ]));
            }
            Fixture::Names => {
                self.microphone_listing = None;
                self.configure_controllers(vec![
                    pad(&"W".repeat(40), "xbox-1", Origin::Usb),
                    pad("Åå Øø Ææ pad", "switch-2", Origin::Bluetooth),
                    pad("Pad: (A+B) 100% \"x\" it's", "generic-3", Origin::Dongle),
                ]);
                let _rejection = self.dispatch(DispatchInput::Microphones(vec![
                    mic("long-name", &"M".repeat(40)),
                    mic("accents", "Åå Øø Ææ"),
                    mic("marks", "Mic: (A+B) 100% \"x\" it's"),
                ]));
            }
            Fixture::Update { version } => {
                let current = self.update_state().info();
                let installed = current.installed.clone().or_else(|| {
                    (!self.update_state().has_read_running_version()).then(|| {
                        format!(
                            "v{}",
                            option_env!("TEHUTI_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
                        )
                    })
                });
                let info = tehuti_core::update::ReleaseInfo {
                    installed,
                    previous: current.previous.clone(),
                    available: Some(version.as_str().to_owned()),
                };
                self.set_release_info(info);
            }
        }
    }

    pub fn configure_display_modes(&mut self, modes: Vec<String>, current: usize) {
        let _rejection = self.dispatch(DispatchInput::DisplayModes { modes, current });
    }

    pub fn display_mode_applied(&mut self, current: Option<usize>) {
        self.advance_time();
        let _rejection = self.dispatch(DispatchInput::ModeApplied(current));
    }

    pub fn display_mode_saved(&mut self, result: std::io::Result<()>) {
        if let Err(error) = result {
            tracing::warn!(%error, "display mode persistence failed");
            self.show_notice("mode not saved");
        }
    }

    pub fn take_settings_request(&mut self) -> Option<(usize, bool)> {
        self.settings_display.requests.pop_front()
    }

    #[must_use]
    pub const fn settings(&self) -> &tehuti_core::dispatch::Settings {
        self.dispatch.settings()
    }

    #[expect(clippy::too_many_lines, reason = "effect routing is centralized here")]
    fn run_effect(&mut self, effect: DispatchEffect) -> Option<DispatchInput> {
        if matches!(effect, DispatchEffect::MovePointer { .. }) {
            self.record_sample("effect", "pointer", &effect);
        } else if matches!(effect, DispatchEffect::Scroll { .. }) {
            self.record_sample("effect", "scroll", &effect);
        } else if !matches!(
            effect,
            DispatchEffect::PollSpeech(_)
                | DispatchEffect::PollSources
                | DispatchEffect::Supervise
                // Loop ticks offered to plugins are not timeline events either.
                | DispatchEffect::QueryPlugin(Event::Tick { .. })
                | DispatchEffect::DispatchPlugin {
                    event: Event::Tick { .. },
                    ..
                }
        ) {
            self.record_debug("effect", &effect);
        }
        match effect {
            DispatchEffect::ReadClock => Some(DispatchInput::ClockRead(self.read_clock())),
            DispatchEffect::InvalidReply => {
                tracing::error!("invalid dispatch reply");
                None
            }
            DispatchEffect::QueryPlugin(event) => Some(DispatchInput::PluginActive(
                self.plugins
                    .as_mut()
                    .is_some_and(|plugins| plugins.active(&event)),
            )),
            DispatchEffect::DispatchPlugin { event, route } => {
                let request = self
                    .plugins
                    .as_mut()
                    .and_then(|plugins| plugins.dispatch(&event, route));
                Some(DispatchInput::PluginRequest(request))
            }
            DispatchEffect::Supervise => {
                let exited = self
                    .plugins
                    .as_mut()
                    .map_or_else(Vec::new, crate::plugins::Plugins::supervise);
                if !exited.is_empty() {
                    self.refresh_speech_vocabulary();
                }
                Some(DispatchInput::Supervised(exited))
            }
            DispatchEffect::ConfirmSecret(state) => Some(DispatchInput::SecretConfirmation(
                if matches!(self.driver_clock, crate::driver::Clock::Synthetic) {
                    false
                } else {
                    self.handle_secret_confirmation_button(state)
                },
            )),
            DispatchEffect::SpeechCommand(command) => {
                Some(DispatchInput::SpeechSent(self.send_speech_command(&command)))
            }
            DispatchEffect::PollSpeech(elapsed) => {
                Some(DispatchInput::SpeechPolled(self.poll_speech(elapsed)))
            }
            DispatchEffect::UnlockWallpapers => {
                match crate::wallpaper::unlock() {
                    Ok(_) => self.show_notice("WALLPAPERS UNLOCKED"),
                    Err(error) => {
                        tracing::warn!(%error, "wallpaper unlock failed");
                        self.show_notice("UNLOCK NOT SAVED");
                    }
                }
                let (names, locked, current) = crate::wallpaper::choices();
                let _rejection = self.dispatch(DispatchInput::Wallpapers {
                    names,
                    locked,
                    current,
                });
                None
            }
            effect @ (DispatchEffect::ChooseLauncher(_)
            | DispatchEffect::LauncherUsed(_)
            | DispatchEffect::OpenLauncher(_)
            | DispatchEffect::ConfigureCurrentContext { .. }
            | DispatchEffect::ReadVolume
            | DispatchEffect::SetVolume(_)
            | DispatchEffect::SetMute(_)
            | DispatchEffect::ToggleMute
            | DispatchEffect::SetMicrophoneMute(_)
            | DispatchEffect::ToggleMicrophoneMute
            | DispatchEffect::ListAudioOutputs
            | DispatchEffect::SelectAudioOutputId(_)
            | DispatchEffect::SelectAudioOutput(_)
            | DispatchEffect::ReadBrightness
            | DispatchEffect::SetBrightness(_)
            | DispatchEffect::ReadWindowSize(_)
            | DispatchEffect::SetWindowSize { .. }
            | DispatchEffect::LayoutCommand(_)
            | DispatchEffect::AdjusterValue { .. }
            | DispatchEffect::SettingsMode(_)
            | DispatchEffect::PersistMode(_)
            | DispatchEffect::SettingsBarFont(_)
            | DispatchEffect::SettingsBarCorner(_)
            | DispatchEffect::SetUpdateChannel(_)
            | DispatchEffect::SettingsModalityLog(_)
            | DispatchEffect::SettingsScale(_)
            | DispatchEffect::WallpaperPreview(_)
            | DispatchEffect::WallpaperSave(_)
            | DispatchEffect::SettingsController(_)
            | DispatchEffect::PersistControllerTalk(_, _)
            | DispatchEffect::PersistControllerDeadzone(_, _)
            | DispatchEffect::RecentreController(_)
            | DispatchEffect::PersistController(_)
            | DispatchEffect::SettingsMicrophone(_)
            | DispatchEffect::SettingsSpeechEngine(_)
            | DispatchEffect::SettingsSpeechLocation(_)
            | DispatchEffect::SettingsControllerEnabled { .. }
            | DispatchEffect::SettingsMicrophoneEnabled { .. }
            | DispatchEffect::ListMicrophones
            | DispatchEffect::ListRemoteHosts
            | DispatchEffect::ConnectRemoteMicrophone { .. }
            | DispatchEffect::RetrySpeech
            | DispatchEffect::PasswordSpeechIgnored
            | DispatchEffect::Playback(_)
            | DispatchEffect::ShowInfo(_)
            | DispatchEffect::DismissInfo
            | DispatchEffect::RunMenuCommand(_)
            | DispatchEffect::MovePointer { .. }
            | DispatchEffect::Scroll { .. }
            | DispatchEffect::Click { .. }
            | DispatchEffect::MouseMode(_)
            | DispatchEffect::PollSources
            | DispatchEffect::Chord(_)
            | DispatchEffect::ConfirmPressed(_)
            | DispatchEffect::ResetSecretFocus
            | DispatchEffect::Apply(_)
            | DispatchEffect::ZoomRepeat(_)
            | DispatchEffect::PluginAction(_)
            | DispatchEffect::PluginRejected(_)
            | DispatchEffect::Handle(_)
            | DispatchEffect::FocusGapExpired
            | DispatchEffect::SpeechFailed { .. }
            | DispatchEffect::TranscriptReceived { .. }
            | DispatchEffect::GuideChord { .. }
            | DispatchEffect::SpeechRouted { .. }
            | DispatchEffect::SaveDestination { .. }
            | DispatchEffect::ApplyUpdate
            | DispatchEffect::ApplyRollback
            | DispatchEffect::RestartIntoUpdate
            | DispatchEffect::UpdateNotice(_)
            | DispatchEffect::Desktop(_)) => {
                self.carry_out(effect, None);
                None
            }
        }
    }

    fn poll_speech(&mut self, elapsed: core::time::Duration) -> Vec<tehuti_core::speech::SpeechInput> {
        let replies = self
            .speech_process
            .as_mut()
            .map_or_else(Vec::new, |process| process.poll_replies(elapsed));
        for reply in &replies {
            self.note_speech_ready(&reply.input);
            if let Some(page) = &self.dispatch.settings().test_speech {
                self.testing.remember_run(page, reply);
            }
        }
        while let Some(notice) = self
            .speech_process
            .as_mut()
            .and_then(crate::speech::SpeechProcess::take_notice)
        {
            if self.settings().test_speech.is_none() {
                self.show_notice(&notice);
            }
        }
        replies.into_iter().map(|reply| reply.input).collect()
    }

    fn queue_settings(&mut self, index: usize, persist: bool) {
        self.settings_display.requests.push_back((index, persist));
    }

    fn run_menu_command(&mut self, command: tehuti_core::menu::Command) {
        if command == tehuti_core::menu::Command::ToggleRecording {
            if self.recording_active() {
                self.stop_recording();
            } else {
                self.start_recording();
            }
            return;
        }
        if command == tehuti_core::menu::Command::StartRecording {
            self.start_recording();
            return;
        }
        if command == tehuti_core::menu::Command::StopRecording {
            self.stop_recording();
            return;
        }
        if let Some(saved) = crate::screenshot::save_capture(self, command) {
            match saved {
                Ok(path) => self.show_notice(&format!("SCREENSHOT SAVED: {}", path.display())),
                Err(error) => self.show_notice(&format!("SCREENSHOT FAILED: {error}")),
            }
            return;
        }
        if command == tehuti_core::menu::Command::Restart {
            self.apply(&Action::Restart);
            return;
        }
        if command == tehuti_core::menu::Command::CloseHolder {
            self.close_display_holders();
            return;
        }
        if let Some(status) = self.menu_config.session_exit_status(command) {
            self.scan_display_holders();
            if let Some(warning) = crate::drm_holders::warning(&self.holders_cache) {
                tracing::warn!(%warning, "leaving the session with clients holding the display");
                self.show_notice(&warning);
                // Leave after the notice has been on screen for a moment.
                if self.exit_hold.is_none() {
                    let now = Instant::now();
                    self.exit_hold = Some((status, now.checked_add(HANDOFF_WARNING_HOLD).unwrap_or(now)));
                }
                return;
            }
            self.leave_session(status);
            return;
        }
        let result = self
            .launch_socket
            .as_deref()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotConnected, "no compositor socket"))
            .and_then(|socket| {
                crate::system_menu::execute(&self.menu_config, command, socket, self.failures.0.clone())
            });
        if let Err(error) = result {
            let label = self.menu_config.label(command);
            tracing::warn!(?command, %error, "system menu command failed");
            self.show_notice(&format!("{label} FAILED: {error}"));
        }
    }

    fn leave_session(&mut self, status: u8) {
        self.speech_input(tehuti_core::speech::SpeechInput::Cancel);
        self.dispatch.close_keyboard();
        self.finish_control_keyboard();
        self.session_exit_status = Some(status);
        self.quit_requested = true;
    }

    fn close_display_holders(&mut self) {
        self.scan_display_holders();
        let closed = crate::drm_holders::close(
            &self.holders_cache,
            std::process::id(),
            crate::drm_holders::terminate,
        );
        let mut lines: Vec<String> = closed
            .closed
            .iter()
            .map(|holder| format!("CLOSED {} (pid {})", holder.command, holder.pid))
            .collect();
        lines.extend(
            closed.failed.iter().map(|(holder, error)| {
                format!("CLOSE FAILED {} (pid {}): {error}", holder.command, holder.pid)
            }),
        );
        if lines.is_empty() {
            lines.push("NO PROGRAM HOLDS THE DISPLAY".into());
        }
        tracing::info!(?lines, "closed display holders");
        self.show_notice(&lines.join("\n"));
        self.scan_display_holders();
    }

    pub fn start_media(&mut self, address: Option<String>) {
        match media::Media::start(address) {
            Ok(media) => self.media = Some(media),
            Err(error) => tracing::warn!(%error, "media worker unavailable"),
        }
    }

    pub fn connect_program_notices(&self) {
        let _installed = crate::outside::NOTICES.set(self.failures.0.clone());
    }

    fn poll_failures(&mut self) {
        while let Ok(failure) = self.failures.1.try_recv() {
            tracing::warn!(%failure, "outside program failed");
            self.show_notice(&failure);
        }
    }

    fn open_launcher(&mut self, request: &tehuti_core::unit_verbs::LauncherRequest) {
        self.show_launcher(request, false);
    }

    fn show_launcher(&mut self, request: &tehuti_core::unit_verbs::LauncherRequest, typed: bool) {
        let launcher = self.launcher.show(
            request,
            typed,
            self.speech_context.as_deref(),
            &self.speech_title,
            self.dispatch.core().contexts(),
            self.dispatch.core().level(),
        );
        let _rejection = self.dispatch(DispatchInput::Launcher(Box::new(launcher)));
    }

    fn follow_launcher_route(&mut self, route: crate::destinations::Route) {
        use crate::destinations::Target;
        for step in route.steps {
            match step.target {
                Target::Workspace(identity) => {
                    if let Err(error) = self
                        .placement
                        .focus_workspace_id(tehuti_core::layout::WorkspaceId(identity))
                    {
                        tracing::warn!(%error, "launcher workspace focus failed");
                    }
                    self.place_layout();
                }
                Target::Menu(key) => {
                    if let Some(command) = tehuti_core::menu::ITEMS
                        .into_iter()
                        .find(|command| command.key() == key)
                    {
                        let _rejection = self.dispatch(DispatchInput::Menu(command));
                    }
                }
                Target::Aspect(phrase) => {
                    if let Ok(text) = tehuti_protocol::Text::new(phrase) {
                        self.say(text);
                    }
                }
                Target::Desktop(entry) => {
                    if let Ok(entry) = tehuti_protocol::Text::new(entry) {
                        self.launch_application(&entry);
                    }
                }
                Target::Action(action) => {
                    self.apply(&action);
                }
                Target::Window(identity) => self.focus_launcher_window(identity),
                Target::Application(app_id) => {
                    let app = AppIdentity::new(&app_id);
                    if let Some(identity) = self
                        .launcher
                        .windows()
                        .iter()
                        .find(|window| app.matches(AppIdentity::new(&window.app_id)))
                        .map(|window| window.identity)
                    {
                        self.focus_launcher_window(identity);
                    }
                }
                Target::Url(url) => self.launch_url(&url),
            }
        }
    }

    fn focus_launcher_window(&mut self, identity: u64) {
        if let Err(error) = self.placement.focus_destination(identity) {
            tracing::warn!(%error, "launcher focus failed");
        }
        let ended_desktop = self.end_desktop_view();
        self.place_layout();
        if ended_desktop {
            self.move_pointer();
        }
    }

    fn launch_url(&mut self, url: &str) {
        if !self.launcher.launch_url(url, self.launch_socket.as_deref()) {
            self.show_launch_failure();
        }
    }

    /// Runs an effect that needs no reply; `run_effect` answers the queries.
    #[expect(clippy::too_many_lines, reason = "one flat table of every effect")]
    fn carry_out(&mut self, effect: DispatchEffect, responder: Option<crate::ctl::Responder>) {
        use tehuti_core::speech::SpeechFailure;
        match effect {
            DispatchEffect::ConfigureCurrentContext { app_id } => {
                self.show_notice(&app_id.map_or_else(
                    || "NO FOCUSED APP CONTEXT".to_owned(),
                    |app_id| format!("CONTEXT: {app_id}"),
                ));
            }
            DispatchEffect::OpenLauncher(request) => {
                self.open_launcher(&request);
            }
            DispatchEffect::LauncherUsed(usage) => {
                tracing::debug!("{}", crate::launcher_log::line(&usage));
            }
            DispatchEffect::ChooseLauncher(index) => {
                if let Some(route) = self
                    .launcher
                    .choose(index, self.placement.is_empty(), Instant::now())
                {
                    self.follow_launcher_route(route);
                }
            }
            DispatchEffect::ReadVolume => self.volume_request(crate::volume::Request::Read, responder),
            DispatchEffect::SetVolume(value) => {
                self.volume_request(crate::volume::Request::Set(value), responder);
            }
            DispatchEffect::SetMute(muted) => {
                self.volume_request(crate::volume::Request::SetMute(muted), responder);
            }
            DispatchEffect::ToggleMute => self.volume_request(crate::volume::Request::ToggleMute, responder),
            DispatchEffect::SetMicrophoneMute(muted) => {
                self.volume_request(crate::volume::Request::SetMicrophoneMute(muted), responder);
            }
            DispatchEffect::ToggleMicrophoneMute => {
                self.volume_request(crate::volume::Request::ToggleMicrophoneMute, responder);
            }
            DispatchEffect::ListAudioOutputs => {
                self.volume_request(crate::volume::Request::ListOutputs, responder);
            }
            DispatchEffect::SelectAudioOutputId(node_id) => {
                self.volume_request(crate::volume::Request::SelectOutputId(node_id), responder);
            }
            DispatchEffect::SelectAudioOutput(query) => {
                self.volume_request(crate::volume::Request::SelectOutput(query), responder);
            }
            DispatchEffect::ReadBrightness => {
                self.brightness_request(crate::brightness::Request::Read, responder);
            }
            DispatchEffect::SetBrightness(value) => {
                self.brightness_request(crate::brightness::Request::Set(value), responder);
            }
            DispatchEffect::ReadWindowSize(axis) => {
                let size = (!self.desktop_shown())
                    .then(|| axis.read(&self.placement.snapshot()))
                    .flatten();
                let _rejection = self.dispatch(DispatchInput::WindowSize(size));
            }
            DispatchEffect::SetWindowSize { axis, millionths } => {
                self.apply_layout_command(axis.command(millionths));
            }
            DispatchEffect::LayoutCommand(step) => {
                self.apply_layout_command(step.command());
            }
            DispatchEffect::Desktop(action) => self.apply_desktop(action),
            DispatchEffect::AdjusterValue {
                plugin,
                name,
                value,
                finished,
            } => {
                if let Some(plugins) = &mut self.plugins {
                    plugins.adjuster_value(plugin, name, value, finished);
                }
            }
            DispatchEffect::SettingsScale(scale) => self.persist_display_scale(scale),
            DispatchEffect::WallpaperPreview(index) => {
                if let Err(error) = crate::wallpaper::preview(index) {
                    tracing::warn!(%error, "wallpaper preview failed");
                }
            }
            DispatchEffect::WallpaperSave(index) => {
                if let Err(error) = self.save_wallpaper(index) {
                    tracing::warn!(%error, "wallpaper save failed");
                    self.show_notice("WALLPAPER NOT SAVED");
                }
            }
            DispatchEffect::SettingsModalityLog(enabled) => self.choose_modality_log(enabled),
            DispatchEffect::SetUpdateChannel(channel) => self.switch_update_channel(channel),
            DispatchEffect::SettingsBarCorner(corner) => self.save_corner(corner),
            DispatchEffect::SettingsBarFont(font) => {
                let result = self
                    .bar_font_store
                    .as_ref()
                    .ok_or_else(|| std::io::Error::other("bar font store unavailable"))
                    .and_then(|store| store.write(font.label()));
                match result {
                    Ok(()) => {
                        let _rejection = self.dispatch(DispatchInput::BarFont(font));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "bar font was not saved");
                        self.show_notice("BAR FONT WAS NOT SAVED");
                    }
                }
            }
            DispatchEffect::SettingsMode(index) => self.queue_settings(index, false),
            DispatchEffect::PersistMode(index) => self.queue_settings(index, true),
            DispatchEffect::SettingsController(choice) => self.choose_controller(&choice, false),
            DispatchEffect::PersistControllerTalk(controller_name, _) => {
                let pressed = self.settings().input.pressed_buttons.clone();
                let bindings = self.settings().input.controller_bindings();
                self.save_input_choice(|store| {
                    if !pressed.contains_key(&controller_name) {
                        store.set_controller_bindings(&bindings)?;
                    }
                    store.set_pressed_buttons(&pressed)
                });
                if let Some(name) = self.settings().input.active_controller.clone() {
                    self.activate_controller(name);
                }
            }
            DispatchEffect::PersistControllerDeadzone(name, deadzone) => {
                tracing::info!(%name, deadzone, "controller deadzone set");
                let deadzones = self.settings().input.controller_deadzones.clone();
                self.save_input_choice(|store| store.set_controller_deadzones(&deadzones));
            }
            DispatchEffect::RecentreController(name) => self.recentre_requests.push(name),
            DispatchEffect::PersistController(choice) => self.choose_controller(&choice, true),
            DispatchEffect::SettingsSpeechEngine(engine) => self.choose_speech_engine(engine),
            DispatchEffect::SettingsSpeechLocation(location) => {
                self.save_input_choice(|store| store.set_speech_location(location));
            }
            DispatchEffect::SettingsMicrophone(choice) => self.choose_microphone(&choice),
            DispatchEffect::SettingsControllerEnabled { name, enabled } => {
                tracing::info!(%name, enabled, "controller enabled");
                self.disabled_controllers = self.settings().input.disabled_controllers();
                let disabled = self.disabled_controllers.clone();
                self.save_input_choice(|store| store.set_disabled_controllers(&disabled));
            }
            DispatchEffect::SettingsMicrophoneEnabled { name, enabled } => {
                tracing::info!(%name, enabled, "microphone enabled");
                let disabled = self.settings().input.disabled_microphones.clone();
                self.save_input_choice(|store| store.set_disabled_microphones(&disabled));
            }
            DispatchEffect::ListMicrophones => {
                if matches!(self.driver_clock, crate::driver::Clock::Live) {
                    self.microphone_listing = Some(crate::input_choice_store::list_microphones());
                }
            }
            DispatchEffect::ListRemoteHosts => {
                if matches!(self.driver_clock, crate::driver::Clock::Live) {
                    self.remote_host_listing = Some(crate::remote_hosts::list_remote_hosts());
                }
            }
            DispatchEffect::ConnectRemoteMicrophone { host } => {
                tracing::info!(%host, "remote microphone requested");
                self.show_notice(&format!("CONNECTING TO {}", host.to_uppercase()));
                self.microphone_listing = Some(crate::input_choice_store::list_microphones());
            }
            DispatchEffect::PasswordSpeechIgnored => {
                tracing::info!("push-to-talk ignored: password field active");
            }
            DispatchEffect::Playback(goal) => {
                if !self.media.as_ref().is_some_and(|media| media.request(goal)) {
                    self.show_notice(media::NOTICE);
                }
            }
            DispatchEffect::ShowInfo(item) => self.show_info_notice(item),
            DispatchEffect::DismissInfo => self.dismiss_info_notice(),
            DispatchEffect::RunMenuCommand(command) => self.run_menu_command(command),
            DispatchEffect::MovePointer { x, y } => {
                self.record_event("pointer_motion", &serde_json::json!({"x": x, "y": y}));
                #[expect(
                    clippy::float_arithmetic,
                    reason = "core pointer deltas use millionths of a pixel"
                )]
                self.pointer_motion(f64::from(x) / 1_000_000.0, f64::from(y) / 1_000_000.0);
            }
            DispatchEffect::Scroll { x, y } => {
                self.record_event("pointer_scroll", &serde_json::json!({"x": x, "y": y}));
                #[expect(
                    clippy::float_arithmetic,
                    reason = "core scroll deltas use millionths of a unit"
                )]
                self.pointer_scroll(f64::from(x) / 1_000_000.0, f64::from(y) / 1_000_000.0);
            }
            DispatchEffect::Click { button, pressed } => self.pointer_click(button, pressed),
            DispatchEffect::MouseMode(active) => {
                self.mouse_mode = active;
                if !active {
                    self.show_notice("MOUSE MODE OFF");
                } else if self.notice_text.as_deref() == Some("MOUSE MODE OFF") {
                    self.notice_text = None;
                    self.notice_until = None;
                }
                self.move_pointer();
            }
            DispatchEffect::PollSources => {
                self.sync_secret_prompt();
                self.poll_secret_lookup();
                self.poll_launchers();
                self.poll_microphones();
                self.poll_remote_hosts();
                self.poll_failures();
                if self.media.as_ref().is_some_and(media::Media::failed) {
                    self.show_notice(media::NOTICE);
                }
                self.poll_corner();
                self.poll_volume();
                self.poll_update();
                self.poll_brightness();
            }
            DispatchEffect::ApplyUpdate => self.apply_update(),
            DispatchEffect::ApplyRollback => self.apply_rollback(),
            DispatchEffect::RestartIntoUpdate => {
                self.apply(&Action::Restart);
                self.restart = Restart::IntoUpdate;
            }
            DispatchEffect::UpdateNotice(text) => self.show_notice(&text),
            DispatchEffect::ConfirmPressed(pressed) => self.confirmation.confirm_pressed(pressed),
            DispatchEffect::ResetSecretFocus => {
                self.reset_secret_confirmation_for_focus();
            }
            DispatchEffect::Apply(action) => self.apply(&action),
            DispatchEffect::ZoomRepeat(action) => self.apply_zoom_repeat(&action),
            DispatchEffect::PluginAction(action) => self.apply_plugin_action(&action),
            DispatchEffect::Chord(chord) => self.tap_chord(chord),
            DispatchEffect::ReadClock
            | DispatchEffect::InvalidReply
            | DispatchEffect::PluginRejected(_)
            | DispatchEffect::QueryPlugin(_)
            | DispatchEffect::DispatchPlugin { .. }
            | DispatchEffect::Supervise
            | DispatchEffect::ConfirmSecret(_)
            | DispatchEffect::SpeechCommand(_)
            | DispatchEffect::PollSpeech(_)
            | DispatchEffect::UnlockWallpapers => {}
            DispatchEffect::Handle(event) => {
                if matches!(event, Event::Speech { .. }) {
                    self.recording_modality(crate::modality_log::Modality::Voice, |compositor| {
                        compositor.handle(&event);
                    });
                } else {
                    self.handle(&event);
                }
            }
            DispatchEffect::FocusGapExpired => tracing::info!(
                windows = ?self.launcher.windows(),
                "focus stayed on no window past the grace; the desktop takes the pad"
            ),
            DispatchEffect::RetrySpeech => {
                if let Some(process) = &mut self.speech_process {
                    process.retry();
                }
            }
            DispatchEffect::SpeechFailed { session, reason } => {
                if self.speech_log.is_some() {
                    let take = self.speech_take_before(None);
                    self.record_speech_take(take);
                }
                tracing::warn!(session, ?reason, "speech transcription failed");
                self.show_notice(match reason {
                    SpeechFailure::Silent => "MIC SILENT",
                    SpeechFailure::TooShort => "HOLD TO TALK",
                    SpeechFailure::Recorder => "RECORDER FAILED",
                    SpeechFailure::NoMicrophone => "NO MICROPHONE",
                    SpeechFailure::Transcription => "SPEECH FAILED",
                });
            }
            DispatchEffect::TranscriptReceived {
                session,
                text,
                admitted,
                number,
            } => {
                if self.plugins.is_some() {
                    self.sync_adjusters();
                }
                if let Some(number) = number
                    && self.speech_log.is_some()
                {
                    let take = self.speech_take_before(Some(text.as_str()));
                    self.speech_takes.push((number, take));
                }
                log_transcript(session, &text, admitted);
            }
            DispatchEffect::GuideChord { button, ran } => {
                let stamp = self.modality_stamp();
                if let Some(log) = &mut self.modality_log {
                    log.guide_chord(button, self.dispatch.core().level(), ran, stamp);
                }
            }
            DispatchEffect::SpeechRouted {
                number,
                said,
                outcome,
            } => {
                if number.is_some() || matches!(self.driver_clock, crate::driver::Clock::Synthetic) {
                    self.settle_speech(number, &said, &outcome);
                }
                if let tehuti_core::Said::Words {
                    text, first, fuzzy, ..
                } = &said
                {
                    if let Some(fuzzy_match) = fuzzy {
                        tracing::info!(
                            text = text.as_str(),
                            phrase = fuzzy_match.phrase,
                            score = %thousandths(fuzzy_match.score),
                            "speech fuzzy matched"
                        );
                    }
                    log_speech_route(
                        text,
                        first.as_ref(),
                        matches!(outcome, tehuti_core::SpeechOutcome::Plugin { .. }),
                    );
                }
            }
            DispatchEffect::SaveDestination { name } => {
                self.flush_held_utterance();
                self.save_destination(&name);
            }
        }
    }

    fn reset_secret_confirmation_for_focus(&mut self) {
        self.confirmation.focus_changed(self.live_secret_focus());
        self.sync_secret_prompt();
    }

    fn live_secret_focus(&self) -> Option<WlSurface> {
        self.keyboard
            .current_focus()
            .filter(smithay::reexports::wayland_server::Resource::is_alive)
    }

    #[must_use]
    pub const fn quit_requested(&self) -> bool {
        self.quit_requested
    }

    #[must_use]
    pub const fn log_out_requested(&self) -> bool {
        matches!(self.session_exit_status, Some(21))
    }

    #[must_use]
    pub const fn restart_requested(&self) -> bool {
        !matches!(self.restart, Restart::None)
    }

    #[must_use]
    pub const fn update_restart_requested(&self) -> bool {
        matches!(self.restart, Restart::IntoUpdate)
    }

    /// Requests a one-use controller confirmation for the focused surface.
    pub fn request_secret_delivery(&mut self, reference: tehuti_protocol::SecretReference) -> bool {
        let Some(focus) = self
            .keyboard
            .current_focus()
            .filter(smithay::reexports::wayland_server::Resource::is_alive)
        else {
            return false;
        };
        let target = smithay::wayland::compositor::with_states(&focus, |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                .map(|attributes| {
                    let attributes = attributes
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    attributes
                        .title
                        .as_ref()
                        .filter(|title| !title.trim().is_empty())
                        .cloned()
                        .or_else(|| attributes.app_id.clone())
                        .unwrap_or_else(|| "unknown window".into())
                })
        })
        .unwrap_or_else(|| "unknown window".into());
        let requested = self
            .confirmation
            .request(reference, &target, Some(&focus), self.clock_elapsed());
        self.sync_secret_prompt();
        requested
    }

    fn sync_secret_prompt(&mut self) {
        let visible = self.secret_confirmation_text().is_some();
        if visible != self.dispatch.secret_prompt_visible() {
            let _rejection = self.dispatch(DispatchInput::SecretPrompt(visible));
        }
    }

    #[must_use]
    pub fn secret_confirmation_text(&self) -> Option<String> {
        if self.dispatch.core().menu().is_some() {
            return None;
        }
        self.confirmation
            .text(self.live_secret_focus().as_ref(), self.clock_elapsed())
    }

    /// Records that a damaged frame containing the confirmation was submitted.
    pub fn note_secret_confirmation_frame_submitted(&mut self) {
        self.confirmation
            .frame_submitted(self.live_secret_focus().as_ref(), self.clock_elapsed());
    }

    fn handle_secret_confirmation_button(&mut self, state: tehuti_protocol::ButtonState) -> bool {
        let consumed =
            self.confirmation
                .button(state, self.live_secret_focus().as_ref(), self.clock_elapsed());
        self.sync_secret_prompt();
        consumed
    }

    fn poll_secret_lookup(&mut self) {
        let focus = self.live_secret_focus();
        let Some(delivery) = self.confirmation.poll(focus.as_ref(), self.clock_elapsed()) else {
            return;
        };
        let Some(focus) = focus else {
            return;
        };
        let keymap = self.text_keys.clone();
        let seat = self.seat.clone();
        let delivered = delivery.deliver(&keymap, |(keycode, modifiers)| {
            focus.modifiers(&seat, self, modifiers, SERIAL_COUNTER.next_serial());
            self.tap_keycode(keycode);
            focus.modifiers(
                &seat,
                self,
                ModifiersState::default(),
                SERIAL_COUNTER.next_serial(),
            );
        });
        if !delivered {
            self.confirmation.delivery_unavailable(self.clock_elapsed());
        }
    }

    fn apply_zoom_repeat(&mut self, action: &Action) {
        self.release_due_keys();
        if !self.pending_sequence.is_empty() || self.taps.has_held() {
            return;
        }
        self.apply(action);
    }

    /// Carries out one action from the core step.
    fn apply(&mut self, action: &Action) {
        match action {
            Action::Key { key, mods } if !self.pending_sequence.is_empty() => {
                self.queue_step(PendingStep::Sequence(tehuti_protocol::SequenceStep::Key {
                    key: *key,
                    mods: mods.clone(),
                }));
            }
            Action::Key { key, mods } => {
                let _sent: bool = self.tap_with_modifiers(*key, mods);
                let (app_id, title) = self.focused_window_label();
                tracing::info!(?key, ?app_id, ?title, "key delivered to focused window");
            }
            Action::KeyDown { key } if !self.pending_sequence.is_empty() => {
                self.queue_step(PendingStep::KeyDown(*key));
            }
            Action::KeyUp { key } if !self.pending_sequence.is_empty() => {
                self.queue_step(PendingStep::KeyUp(*key));
            }
            Action::KeyDown { key } => self.press_held_key(*key),
            Action::KeyUp { key } => self.release_held_key(*key),
            Action::Text { text } if self.taps.has_held() || !self.pending_sequence.is_empty() => {
                self.queue_step(PendingStep::Sequence(tehuti_protocol::SequenceStep::Text {
                    text: text.clone(),
                }));
            }
            Action::Text { text } => self.deliver_text(text),
            Action::Sequence { steps } => self.queue_sequence(steps),
            Action::SecretRequest { reference } => {
                if !self.request_secret_delivery(reference.clone()) {
                    self.confirmation.delivery_unavailable(self.clock_elapsed());
                }
            }
            Action::Quit | Action::Restart => {
                self.restart = if *action == Action::Restart {
                    Restart::Session
                } else {
                    Restart::None
                };
                self.speech_input(tehuti_core::speech::SpeechInput::Cancel);
                self.dispatch.close_keyboard();
                self.finish_control_keyboard();
                self.quit_requested = true;
            }
            Action::Launch { desktop_entry } => self.launch_application(desktop_entry),
            Action::Close => {
                if !self.desktop_shown()
                    && let Some(key) = self.placement.focused().cloned()
                {
                    self.request_close(&key);
                }
            }
            Action::Layout { action } => self.apply_layout(*action),
            Action::Notice { text } => {
                self.show_notice(text.as_str());
            }
            Action::ToggleTicker => self.dispatch.core_mut().toggle_ticker(),
            // The core expands these before any action reaches here.
            Action::UndoDictation | Action::CycleInfo => {}
        }
    }

    fn deliver_text(&mut self, text: &tehuti_protocol::Text) {
        let method = if self.text_input.send(text.as_str()) {
            "text-input"
        } else {
            self.type_text(text.as_str());
            "keys"
        };
        let (app_id, title) = self.focused_window_label();
        tracing::info!(
            characters = text.as_str().chars().count(),
            method,
            ?app_id,
            ?title,
            "text delivered to focused window"
        );
    }

    fn queue_sequence(&mut self, steps: &tehuti_protocol::SequenceSteps) {
        self.queue_steps(
            &steps
                .iter()
                .cloned()
                .map(PendingStep::Sequence)
                .collect::<Vec<_>>(),
        );
    }

    fn queue_steps(&mut self, steps: &[PendingStep]) {
        if self.pending_sequence.len().saturating_add(steps.len()) > tehuti_protocol::MAX_SEQUENCE_STEPS {
            tracing::warn!(
                queued = self.pending_sequence.len(),
                incoming = steps.len(),
                "key sequence queue full; dropping sequence"
            );
            if steps.iter().any(|step| {
                matches!(
                    step,
                    PendingStep::Sequence(tehuti_protocol::SequenceStep::Text { .. })
                )
            }) {
                self.dispatch.core_mut().forget_dictation();
                self.show_notice("KEY SEQUENCE QUEUE FULL; TEXT DROPPED");
            } else {
                self.show_notice("KEY SEQUENCE QUEUE FULL");
            }
            return;
        }
        self.pending_sequence.extend(steps);
        self.drain_pending_sequence();
    }

    fn drop_pending_sequence(&mut self) {
        for key in self.pending_sequence.discard(self.dispatch.core_mut()) {
            self.release_held_key(key);
        }
    }

    fn queue_step(&mut self, step: PendingStep) {
        self.queue_steps(&[step]);
    }

    fn drain_pending_sequence(&mut self) {
        while !self.taps.has_held() {
            let Some(step) = self.pending_sequence.pop_front() else {
                break;
            };
            match step {
                PendingStep::Sequence(tehuti_protocol::SequenceStep::Key { key, mods }) => {
                    if !self.tap_with_modifiers(key, &mods) {
                        self.drop_pending_sequence();
                        break;
                    }
                    let (app_id, title) = self.focused_window_label();
                    tracing::info!(?key, ?app_id, ?title, "key delivered to focused window");
                }
                PendingStep::Sequence(tehuti_protocol::SequenceStep::Text { text }) => {
                    self.deliver_text(&text);
                }
                PendingStep::KeyDown(key) => self.press_held_key(key),
                PendingStep::KeyUp(key) => self.release_held_key(key),
            }
        }
    }

    pub(crate) fn focused_window(&self) -> Option<&LayoutWindow> {
        if self.desktop_shown() {
            return None;
        }
        self.placement
            .placed(|_| 0.0)
            .into_iter()
            .find(|placed| placed.focused)
            .map(|placed| placed.window)
    }

    #[must_use]
    pub const fn desktop_shown(&self) -> bool {
        matches!(self.desktop_view, DesktopView::Desktop)
    }

    pub(crate) fn focused_identity(&self) -> Option<u64> {
        (!self.desktop_shown())
            .then(|| self.placement.focused_destination())
            .flatten()
    }

    const fn end_desktop_view(&mut self) -> bool {
        let was_shown = self.desktop_shown();
        self.desktop_view = DesktopView::Windows;
        was_shown
    }

    fn apply_desktop(&mut self, action: tehuti_core::desktop::DesktopAction) {
        let next = action.apply(self.desktop_shown());
        if next == self.desktop_shown() {
            return;
        }
        self.desktop_view = if next {
            DesktopView::Desktop
        } else {
            DesktopView::Windows
        };
        if next {
            self.dispatch.close_keyboard();
            self.finish_control_keyboard();
            self.release_all_held();
            if self.pointer.is_grabbed() {
                self.pointer
                    .clone()
                    .unset_grab(self, SERIAL_COUNTER.next_serial(), self.pointer_time());
            }
        }
        self.place_layout();
        self.move_pointer();
    }

    /// App id and title of the window holding keyboard focus, for delivery logs.
    fn focused_window_label(&self) -> (Option<String>, Option<String>) {
        self.keyboard
            .current_focus()
            .filter(smithay::reexports::wayland_server::Resource::is_alive)
            .and_then(|focus| {
                smithay::wayland::compositor::with_states(&focus, |states| {
                    states
                        .data_map
                        .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                        .map(|attributes| {
                            let attributes = attributes
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            (attributes.app_id.clone(), attributes.title.clone())
                        })
                })
            })
            .unwrap_or((None, None))
    }

    pub(super) fn show_recording_failure(&mut self, error: &str) {
        self.recording_failure = Some(format!("RECORDING FAILED: {error}\nESC OR B TO DISMISS"));
    }

    /// Replaces the quick info clock and battery source, for tests without hardware.
    pub fn set_quick_info_source(&mut self, source: crate::quick_info::Source) {
        self.quick_info = source;
    }

    fn show_info_notice(&mut self, item: tehuti_core::quick_info::InfoItem) {
        let text = self.quick_info.notice(item);
        self.show_notice(&text);
        self.info_notice = InfoNotice::Active;
    }

    fn dismiss_info_notice(&mut self) {
        if core::mem::take(&mut self.info_notice) == InfoNotice::Active {
            self.notice_text = None;
            self.notice_until = None;
        }
    }

    fn show_notice(&mut self, text: &str) {
        self.info_notice = InfoNotice::Idle;
        self.notice_text = Some(text.into());
        self.notice_until = self.clock_now().checked_add(core::time::Duration::from_secs(3));
    }

    fn press_held_key(&mut self, key: KeyName) {
        if self.held_pad_keys.iter().any(|(held, _)| *held == key) {
            return;
        }
        let Some(keycode) = self.resolve_keysym(key.keysym_name()) else {
            tracing::warn!(?key, "held key unavailable in active keymap");
            return;
        };
        self.held_pad_keys.push((key, keycode));
        self.send_keycode(keycode, smithay::backend::input::KeyState::Pressed);
        let (app_id, title) = self.focused_window_label();
        tracing::info!(?key, ?app_id, ?title, "key held in focused window");
    }

    /// Releases on the keycode the key went down on, even if the keymap changed since.
    fn release_held_key(&mut self, key: KeyName) {
        let Some(index) = self.held_pad_keys.iter().position(|(held, _)| *held == key) else {
            return;
        };
        let (_, keycode) = self.held_pad_keys.remove(index);
        self.send_keycode(keycode, smithay::backend::input::KeyState::Released);
        tracing::info!(?key, "held key released");
    }

    /// Taps a key with Control or Alt held, from the on-screen keyboard's terminal strip.
    fn tap_chord(&mut self, chord: tehuti_core::keyboard::Chord) {
        use tehuti_core::keyboard::ChordKey;
        use tehuti_protocol::Modifier;
        let mut mods = Vec::new();
        if chord.modifiers.control {
            mods.push(Modifier::Ctrl);
        }
        if chord.modifiers.alt {
            mods.push(Modifier::Alt);
        }
        let keycode = match chord.key {
            ChordKey::Named(key) => {
                let _sent: bool = self.tap_with_modifiers(key, &mods);
                return;
            }
            ChordKey::Char(character) => {
                let Some((keycode, level)) = self.text_keys.get(&character).copied() else {
                    tracing::warn!(?character, "chord character unavailable in keymap; skipped");
                    return;
                };
                if level.shift {
                    mods.push(Modifier::Shift);
                }
                keycode
            }
        };
        let _sent: bool = self.tap_keycode_with_modifiers(keycode, &mods);
        tracing::info!(?chord, "chord delivered to focused window");
    }

    /// Resolves a keysym name to a keycode in the active layout.
    fn resolve_keysym(&mut self, name: &str) -> Option<Keycode> {
        let keyboard = self.keyboard.clone();
        let codes = self.shortcut_keycodes.clone();
        keyboard.with_xkb_state(self, |context| {
            let xkb = context
                .xkb()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let symbol = xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS);
            codes.iter().find_map(|(code, layouts)| {
                let layout = smithay::input::keyboard::Layout(xkb.active_layout().0.checked_rem(*layouts)?);
                xkb.raw_syms_for_key_in_layout(*code, layout)
                    .contains(&symbol)
                    .then_some(*code)
            })
        })
    }

    fn tap_with_modifiers(&mut self, key: KeyName, mods: &[tehuti_protocol::Modifier]) -> bool {
        let Some(keycode) = self.resolve_keysym(key.keysym_name()) else {
            tracing::warn!(?key, "shortcut unavailable in active keymap");
            return false;
        };
        self.tap_keycode_with_modifiers(keycode, mods)
    }

    /// The one way to send a modifier: press the real modifier keys so xkb serializes the mask.
    fn tap_keycode_with_modifiers(&mut self, keycode: Keycode, mods: &[tehuti_protocol::Modifier]) -> bool {
        use tehuti_protocol::Modifier;
        let names: Vec<&str> = [
            (Modifier::Ctrl, "Control_L"),
            (Modifier::Alt, "Alt_L"),
            (Modifier::Shift, "Shift_L"),
            (Modifier::Super, "Super_L"),
        ]
        .into_iter()
        .filter(|(modifier, _)| mods.contains(modifier))
        .map(|(_, name)| name)
        .collect();
        let Some(held) = self.resolve_modifiers(&names) else {
            return false;
        };
        self.tap_held(keycode, &held);
        true
    }

    fn resolve_modifiers(&mut self, names: &[&str]) -> Option<Vec<Keycode>> {
        let held = names
            .iter()
            .map(|name| self.resolve_keysym(name))
            .collect::<Option<Vec<_>>>();
        if held.is_none() {
            tracing::warn!(?names, "modifier unavailable in active keymap");
        }
        held
    }

    #[must_use]
    pub const fn holds_tapped_keys(&self) -> bool {
        self.taps.has_held()
    }

    pub const fn instant_taps(&mut self) {
        self.taps.instant_taps();
    }

    fn apply_tap_events(&mut self, events: Vec<(Keycode, bool)>) {
        for (code, pressed) in events {
            self.send_keycode(
                code,
                if pressed {
                    smithay::backend::input::KeyState::Pressed
                } else {
                    smithay::backend::input::KeyState::Released
                },
            );
        }
    }

    /// The hold time the focused context sets for key taps, else the global context's, else the default.
    fn key_hold(&self) -> core::time::Duration {
        let own = self
            .speech_context
            .as_deref()
            .and_then(|app_id| tehuti_core::own_context(self.contexts(), app_id, &self.speech_title))
            .and_then(tehuti_protocol::Context::key_hold_ms);
        let global = || {
            self.contexts()
                .iter()
                .filter(|context| context.app_id() == "*")
                .find_map(tehuti_protocol::Context::key_hold_ms)
        };
        own.or_else(global)
            .map_or(tehuti_core::tap_hold::TAP_HOLD, |millis| {
                core::time::Duration::from_millis(u64::from(millis))
            })
    }

    fn tap_held(&mut self, keycode: Keycode, modifiers: &[Keycode]) {
        let hold = self.key_hold();
        self.taps.set_hold(hold);
        let events = self.taps.tap(self.tap_elapsed(), keycode, modifiers);
        self.apply_tap_events(events);
    }

    pub fn release_due_keys(&mut self) {
        let events = self.taps.tick(self.tap_elapsed());
        self.apply_tap_events(events);
        self.drain_pending_sequence();
    }

    pub fn release_all_held(&mut self) {
        self.drop_pending_sequence();
        let events = self.taps.release_all();
        self.apply_tap_events(events);
    }

    pub fn release_timer_failed(&mut self) {
        self.drop_pending_sequence();
        let events = self.taps.timer_failed();
        self.apply_tap_events(events);
    }

    pub fn take_release_request(&mut self) -> Option<core::time::Duration> {
        self.taps.take_release_request(self.tap_elapsed())
    }

    pub fn release_timer_fired(&mut self) -> Option<core::time::Duration> {
        let (events, delay) = self.taps.timer_fired(self.tap_elapsed());
        self.apply_tap_events(events);
        self.drain_pending_sequence();
        delay.or_else(|| {
            self.taps
                .take_release_request(self.tap_elapsed())
                .map(|wait| wait.max(core::time::Duration::from_millis(1)))
        })
    }

    /// Presses the named modifier keys around one key tap.
    fn tap_keycode_with_keysyms(&mut self, keycode: Keycode, names: &[&str]) {
        let held = names
            .iter()
            .map(|name| self.resolve_keysym(name))
            .collect::<Option<Vec<_>>>();
        let Some(held) = held else {
            tracing::warn!(?names, "modifier unavailable in active keymap");
            return;
        };
        for code in &held {
            self.send_keycode(*code, smithay::backend::input::KeyState::Pressed);
        }
        self.tap_keycode(keycode);
        for code in held.iter().rev() {
            self.send_keycode(*code, smithay::backend::input::KeyState::Released);
        }
    }

    fn tap_keycode(&mut self, keycode: Keycode) {
        for state in [
            smithay::backend::input::KeyState::Pressed,
            smithay::backend::input::KeyState::Released,
        ] {
            self.send_keycode(keycode, state);
        }
    }

    /// Forwards one key from the host keyboard to the focused client.
    ///
    /// Meta is the Guide button and, while Meta is held, the arrows are the d-pad: both go to the core as pad buttons and
    /// the client never sees them.
    pub fn host_key(&mut self, keycode: Keycode, pressed: bool) {
        if pressed && keycode.raw() == ESCAPE_KEYCODE && self.recording_failure.take().is_some() {
            return;
        }
        self.record_event(
            "key",
            &serde_json::json!({"keycode": keycode.raw(), "pressed": pressed}),
        );
        if self.modality_log.is_some() {
            let stamp = self.modality_stamp();
            if let Some(log) = self.modality_log.as_mut() {
                log.key(
                    keycode.raw().saturating_sub(XKB_KEYCODE_OFFSET),
                    pressed,
                    self.speech_context.as_deref(),
                    stamp,
                );
            }
        }
        self.recording_modality(crate::modality_log::Modality::Keyboard, |compositor| {
            compositor.route_host_key(keycode, pressed);
        });
    }

    fn route_host_key(&mut self, keycode: Keycode, pressed: bool) {
        if self.host_key_in_menu(keycode, pressed) {
            return;
        }
        if self.host_key_as_pad(keycode, pressed) {
            return;
        }
        if self.host_key_opens_launcher(keycode, pressed) {
            return;
        }
        if self.host_key_in_launcher(keycode, pressed) {
            return;
        }
        if !pressed && !self.keyboard.pressed_keys().contains(&keycode) {
            return;
        }
        let state = if pressed {
            smithay::backend::input::KeyState::Pressed
        } else {
            smithay::backend::input::KeyState::Released
        };
        self.send_keycode(keycode, state);
    }

    fn host_key_in_menu(&mut self, keycode: Keycode, pressed: bool) -> bool {
        use tehuti_protocol::{ButtonName, ButtonState};
        if let Some(index) = self
            .overlay_host_keys
            .iter()
            .position(|(held, _)| *held == keycode)
        {
            if !pressed {
                let (_, name) = self.overlay_host_keys.remove(index);
                self.handle(&Event::Button {
                    name,
                    state: ButtonState::Released,
                });
            }
            return true;
        }
        let modifiers = self.keyboard.modifier_state();
        if !pressed
            || modifiers.ctrl
            || modifiers.alt
            || modifiers.logo
            || modifiers.shift
            || !self.meta_held.is_empty()
            || self.keyboard.pressed_keys().contains(&keycode)
            || !(self.dispatch.core().menu().is_some() || self.settings().open)
        {
            return false;
        }
        let name = match keycode.raw().saturating_sub(XKB_KEYCODE_OFFSET) {
            103 => ButtonName::DpadUp,
            108 => ButtonName::DpadDown,
            105 => ButtonName::DpadLeft,
            106 => ButtonName::DpadRight,
            28 | 96 => self.pad_family().button(tehuti_core::pad::Role::Confirm),
            _ => return false,
        };
        self.overlay_host_keys.push((keycode, name));
        self.handle(&Event::Button {
            name,
            state: ButtonState::Pressed,
        });
        true
    }

    /// Meta+Space opens the launcher, as the spoken route does; the client never sees the Space.
    fn host_key_opens_launcher(&mut self, keycode: Keycode, pressed: bool) -> bool {
        const KEY_SPACE: u32 = 57;
        if keycode.raw().saturating_sub(XKB_KEYCODE_OFFSET) != KEY_SPACE {
            return false;
        }
        if !pressed {
            // Release consumes a Space that opened the launcher; other releases fall through.
            let consumed = self.consumed_host_keys.contains(&keycode);
            self.consumed_host_keys.retain(|held| *held != keycode);
            return consumed;
        }
        if self.meta_held.is_empty() {
            return false;
        }
        if !self.consumed_host_keys.contains(&keycode) {
            self.consumed_host_keys.push(keycode);
        }
        self.retype_launcher(String::new());
        true
    }

    /// While the launcher is open, typing filters it, Enter opens the selection and Escape closes it.
    ///
    /// This is the fallback when speech is down; the client never sees these keys.
    #[expect(clippy::too_many_lines, reason = "one flat table of launcher keys")]
    fn host_key_in_launcher(&mut self, keycode: Keycode, pressed: bool) -> bool {
        use tehuti_protocol::{ButtonName, ButtonState};
        const KEY_ESC: u32 = 1;
        const KEY_BACKSPACE: u32 = 14;
        const KEY_ENTER: u32 = 28;
        const KEY_KPENTER: u32 = 96;
        const KEY_UP: u32 = 103;
        const KEY_DOWN: u32 = 108;
        if !pressed {
            let consumed = self.consumed_host_keys.contains(&keycode);
            self.consumed_host_keys.retain(|held| *held != keycode);
            return consumed;
        }
        let Some(launcher) = self
            .dispatch
            .launcher()
            .filter(|launcher| launcher.list().is_open())
        else {
            return false;
        };
        let query = launcher.list().slots().heard.clone();
        let family = self.pad_family();
        let code = keycode.raw().saturating_sub(XKB_KEYCODE_OFFSET);
        let press = |this: &mut Self, name: ButtonName| {
            for state in [ButtonState::Pressed, ButtonState::Released] {
                this.handle(&Event::Button { name, state });
            }
        };
        match code {
            KEY_ENTER | KEY_KPENTER => press(self, family.button(tehuti_core::pad::Role::Confirm)),
            KEY_ESC => press(self, family.button(tehuti_core::pad::Role::Back)),
            KEY_UP => press(self, ButtonName::DpadUp),
            KEY_DOWN => press(self, ButtonName::DpadDown),
            KEY_BACKSPACE => {
                let mut query = query;
                let _removed = query.pop();
                self.retype_launcher(query);
            }
            _ => {
                let keyboard = self.keyboard.clone();
                let text = keyboard.with_xkb_state(self, |context| {
                    let xkb = context
                        .xkb()
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let layout = xkb.active_layout();
                    xkb.raw_syms_for_key_in_layout(keycode, layout)
                        .first()
                        .and_then(|symbol| char::from_u32(xkb::keysym_to_utf32(*symbol)))
                        .filter(|character| *character != '\0')
                        .map_or_default(String::from)
                });
                let held = self.keyboard.modifier_state();
                if held.ctrl || held.alt || held.logo || text.is_empty() || text.chars().any(char::is_control)
                {
                    return false;
                }
                self.retype_launcher(format!("{query}{text}"));
            }
        }
        self.consumed_host_keys.push(keycode);
        true
    }

    fn retype_launcher(&mut self, query: String) {
        let request = tehuti_core::unit_verbs::LauncherRequest {
            kind: tehuti_core::unit_verbs::DestinationKind::Application,
            query,
        };
        self.show_launcher(&request, true);
    }

    fn host_key_as_pad(&mut self, keycode: Keycode, pressed: bool) -> bool {
        use tehuti_protocol::{ButtonName, ButtonState};
        const KEY_UP: u32 = 103;
        const KEY_LEFT: u32 = 105;
        const KEY_RIGHT: u32 = 106;
        const KEY_DOWN: u32 = 108;
        const KEY_LEFTMETA: u32 = 125;
        const KEY_RIGHTMETA: u32 = 126;
        let button_state = if pressed {
            ButtonState::Pressed
        } else {
            ButtonState::Released
        };
        let code = keycode.raw().saturating_sub(XKB_KEYCODE_OFFSET);
        if let Some(name) = tehuti_core::dispatch::State::keyboard_shoulder(code) {
            return self.host_shoulder(keycode, name, button_state);
        }
        if matches!(code, KEY_LEFTMETA | KEY_RIGHTMETA) {
            let was_held = !self.meta_held.is_empty();
            self.meta_held.retain(|held| *held != code);
            if pressed {
                self.meta_held.push(code);
            }
            if was_held == self.meta_held.is_empty() {
                self.handle(&Event::Button {
                    name: ButtonName::Guide,
                    state: button_state,
                });
            }
            return true;
        }
        let name = match code {
            KEY_UP => ButtonName::DpadUp,
            KEY_DOWN => ButtonName::DpadDown,
            KEY_LEFT => ButtonName::DpadLeft,
            KEY_RIGHT => ButtonName::DpadRight,
            _ => return false,
        };
        if pressed {
            let reached_client = !self.consumed_host_keys.contains(&keycode)
                && self.keyboard.pressed_keys().contains(&keycode);
            if self.meta_held.is_empty() || reached_client {
                return false;
            }
            if !self.consumed_host_keys.contains(&keycode) {
                self.consumed_host_keys.push(keycode);
            }
        } else if self.consumed_host_keys.contains(&keycode) {
            self.consumed_host_keys.retain(|held| *held != keycode);
        } else {
            return false;
        }
        self.handle(&Event::Button {
            name,
            state: button_state,
        });
        true
    }

    fn host_shoulder(
        &mut self,
        keycode: Keycode,
        name: tehuti_protocol::ButtonName,
        state: tehuti_protocol::ButtonState,
    ) -> bool {
        let held = self.consumed_host_keys.contains(&keycode);
        if state == tehuti_protocol::ButtonState::Pressed {
            if held {
                return true;
            }
            let event = Event::Button { name, state };
            let plugin_active = self
                .plugins
                .as_mut()
                .is_some_and(|plugins| plugins.active(&event));
            if self.keyboard.pressed_keys().contains(&keycode)
                || !self.dispatch.takes_keyboard_shoulder(name, plugin_active)
            {
                return false;
            }
            self.consumed_host_keys.push(keycode);
        } else if held {
            self.consumed_host_keys.retain(|key| *key != keycode);
        } else {
            return !self.keyboard.pressed_keys().contains(&keycode);
        }
        self.handle(&Event::Button { name, state });
        true
    }

    /// Switches to the workspace holding `window`, so a moved column keeps the focus.
    fn follow_window(&mut self, window: Option<WlSurface>) {
        if let Some(window) = window
            && self.placement.follow(&window)
        {
            self.place_layout();
        }
    }

    /// Releases every held host and pad key, so a key held when the host window loses focus or the seat pauses does not stick.
    pub fn release_host_keys(&mut self) {
        if let Some(log) = self.modality_log.as_mut() {
            log.release_keys();
        }
        for (_, name) in core::mem::take(&mut self.overlay_host_keys) {
            self.handle(&Event::Button {
                name,
                state: tehuti_protocol::ButtonState::Released,
            });
        }
        self.release_synthesised_pad_buttons();
        self.consumed_host_keys.clear();
        self.release_client_keys();
    }

    fn release_client_keys(&mut self) {
        self.held_pad_keys.clear();
        for keycode in self.keyboard.pressed_keys() {
            self.send_keycode(keycode, smithay::backend::input::KeyState::Released);
        }
    }

    /// Releases the pad buttons that held host keys stand for, so core never keeps them down.
    fn release_synthesised_pad_buttons(&mut self) {
        use tehuti_protocol::{ButtonName, ButtonState};
        let buttons = [
            (59, ButtonName::LeftBumper),
            (88, ButtonName::RightBumper),
            (103, ButtonName::DpadUp),
            (105, ButtonName::DpadLeft),
            (106, ButtonName::DpadRight),
            (108, ButtonName::DpadDown),
        ];
        let consumed = core::mem::take(&mut self.consumed_host_keys);
        for (code, name) in buttons {
            if consumed
                .iter()
                .any(|key| key.raw().saturating_sub(XKB_KEYCODE_OFFSET) == code)
            {
                self.handle(&Event::Button {
                    name,
                    state: ButtonState::Released,
                });
            }
        }
        self.consumed_host_keys = consumed;
        if !self.meta_held.is_empty() {
            self.meta_held.clear();
            self.handle(&Event::Button {
                name: ButtonName::Guide,
                state: ButtonState::Released,
            });
        }
    }

    fn send_keycode(&mut self, keycode: Keycode, state: smithay::backend::input::KeyState) {
        if state == smithay::backend::input::KeyState::Pressed {
            self.note_client_press();
        }
        let keyboard = self.keyboard.clone();
        let time = self.millis_since_start();
        let _forwarded: Option<()> = keyboard.input(
            self,
            keycode,
            state,
            SERIAL_COUNTER.next_serial(),
            time,
            |_, _, _| FilterResult::Forward,
        );
        self.key_activity
            .note(state == smithay::backend::input::KeyState::Pressed || !keyboard.pressed_keys().is_empty());
        self.flush_focus_change();
    }

    /// Runs the dispatch a keyboard focus change deferred, now that smithay's keyboard lock is free.
    fn flush_focus_change(&mut self) {
        if let Some(input) = self.focus_change_dispatch.take() {
            self.drop_pending_sequence();
            let events = self.taps.flush_focus();
            self.apply_tap_events(events);
            let _rejection = self.dispatch(input);
        }
    }

    fn type_text(&mut self, text: &str) {
        let Some(focus) = self
            .keyboard
            .current_focus()
            .filter(smithay::reexports::wayland_server::Resource::is_alive)
        else {
            tracing::warn!("text action skipped: no focused client");
            return;
        };
        let client = smithay::wayland::compositor::with_states(&focus, |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                .and_then(|attributes| {
                    attributes
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .app_id
                        .clone()
                })
        });
        let surface = smithay::reexports::wayland_server::Resource::id(&focus);
        for character in text.chars() {
            if character == '\n' {
                if let Some(enter) = self.resolve_keysym(KeyName::Enter.keysym_name()) {
                    self.tap_keycode(enter);
                }
                continue;
            }
            if let Some((keycode, modifiers)) = self.text_keys.get(&character).copied() {
                self.tap_keycode_with_keysyms(keycode, &modifier_keys(modifiers));
            } else if let Some((keycode, modifiers)) = self.dead_text_keys.get(&character).copied()
                && let Some((space, _)) = self.text_keys.get(&' ').copied()
            {
                self.tap_keycode_with_keysyms(keycode, &modifier_keys(modifiers));
                self.tap_keycode(space);
            } else {
                tracing::warn!(
                    ?client,
                    ?surface,
                    ?character,
                    "text character unavailable in client keymap; skipped"
                );
            }
        }
    }

    fn millis_since_start(&self) -> u32 {
        u32::try_from(self.clock_elapsed().as_millis()).unwrap_or(u32::MAX)
    }

    fn apply_layout(&mut self, action: tehuti_protocol::LayoutAction) {
        let moved = tehuti_core::layout::follows_moved_window(action)
            .then(|| self.placement.focused().cloned())
            .flatten();
        self.placement.apply(tehuti_core::layout::command_for(action));
        self.place_layout();
        if moved.is_some() {
            self.follow_window(moved);
        }
    }

    /// Applies a tiling command and places the mapped windows.
    ///
    /// Moving a column to another workspace takes the focus along with it.
    pub fn apply_layout_command(&mut self, command: tehuti_core::layout::Command) {
        use tehuti_core::layout::Command;
        let moved = self.placement.focused().cloned();
        self.placement.apply(command);
        self.place_layout();
        if matches!(
            command,
            Command::MoveColumnToWorkspaceUp | Command::MoveColumnToWorkspaceDown
        ) {
            self.follow_window(moved);
        }
    }

    /// The next opening slot while the launcher is visible.
    #[must_use]
    pub fn launcher_slot(&self) -> Option<tehuti_core::layout::Rect> {
        let _launcher = self.dispatch.launcher()?;
        self.placement.preview()
    }

    /// The tiling layout every mapped window is placed by.
    #[must_use]
    pub fn layout_snapshot(&self) -> tehuti_core::layout::Snapshot {
        self.placement.snapshot()
    }

    #[must_use]
    pub fn focus_outline(
        &self,
        output: &Output,
    ) -> Vec<smithay::backend::renderer::element::solid::SolidColorRenderElement> {
        use smithay::utils::Rectangle;
        if self.desktop_shown() {
            return Vec::new();
        }
        let placed = self.placement.placed(|_| 0.0);
        let Some(focused) = placed.iter().find(|placed| placed.focused) else {
            return Vec::new();
        };
        if focused
            .tile
            .as_ref()
            .is_some_and(|(tile, _)| tile.mode == tehuti_core::layout::TileMode::Fullscreen)
        {
            return Vec::new();
        }
        let window = focused.window;
        let (Some(location), Some(area)) = (
            self.space.element_location(window),
            self.space.output_geometry(output),
        ) else {
            return Vec::new();
        };
        if !window.mapped() {
            return Vec::new();
        }
        let location = (
            location.x.saturating_sub(area.loc.x),
            location.y.saturating_sub(area.loc.y),
        );
        let bounds = Rectangle::new(location.into(), window.client_geometry().size);
        let scale = output.current_scale().fractional_scale();
        let mut elements = crate::focus_outline::elements(bounds, scale, &self.focus_outline_ids);
        if let Some(gauge) = self.adjuster()
            && let Some((axis, _)) = gauge.fraction()
        {
            elements.extend(crate::focus_outline::step_marks(
                bounds,
                scale,
                axis,
                usize::try_from(gauge.value()).unwrap_or_default(),
                &self.step_mark_ids,
            ));
        }
        elements
    }

    #[must_use]
    pub fn system_menu(&self) -> Option<tehuti_core::menu::Menu> {
        self.dispatch.core().menu().map(|menu| {
            menu.clone()
                .with_recording(self.recording_active())
                .with_settings_marker(self.dispatch.update().available().is_some())
        })
    }

    #[must_use]
    pub fn voice_bar(&self) -> tehuti_core::bar::Bar {
        let snapshot = self.placement.snapshot();
        let update = self.dispatch.update();
        let mut bar = self
            .dispatch
            .core()
            .bar()
            .clone()
            .with_windows(self.window_bar_titles())
            .with_update_marker(update.available().is_some());
        if let Some(identity) = self.focused_identity()
            && let Some(name) = self
                .launcher
                .table()
                .name_for(&crate::destinations::Target::Window(identity))
        {
            bar = bar.with_destination(name.into());
        }
        if snapshot.focused_window.is_none()
            && let Some(output) = snapshot
                .outputs
                .iter()
                .find(|output| Some(output.output) == snapshot.focused_output)
            && let Some(workspace) = output.workspaces.get(output.active_workspace)
            && let Some(name) = self
                .launcher
                .table()
                .name_for(&crate::destinations::Target::Workspace(workspace.workspace.0))
        {
            bar = bar.with_destination(name.into());
        }
        if let Some(status) = self.plugins.as_ref().and_then(crate::plugins::Plugins::status) {
            bar = bar.with_status(status);
        }
        if let Some(text) = self
            .workspace_feedback
            .text(self.clock_elapsed(), self.launcher.table())
        {
            bar = bar.with_navigation(text);
        }
        self.recording_bar(bar)
    }

    fn window_bar_titles(&self) -> Vec<(String, bool)> {
        if self.desktop_shown() {
            return Vec::new();
        }
        self.placement
            .active_tiles()
            .into_iter()
            .filter_map(|(window, focused)| {
                let toplevel = window.toplevel()?;
                let title = smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
                    let attributes = states
                        .data_map
                        .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()?;
                    let attributes = attributes
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    Some(self.window_chip(attributes.app_id.as_deref(), attributes.title.as_deref()))
                })?;
                Some((title, focused))
            })
            .collect()
    }

    fn window_chip(&self, app_id: Option<&str>, title: Option<&str>) -> String {
        let bar = self.dispatch.core().bar();
        bar.window_label(bar.label(app_id, title.unwrap_or_default()), title, app_id)
    }

    fn recording_bar(&self, bar: tehuti_core::bar::Bar) -> tehuti_core::bar::Bar {
        let mut bar = bar.with_recording(self.recording_active());
        if let Some(gauge) = self
            .adjuster()
            .filter(|gauge| !gauge.is_stepper() || gauge.is_stack())
        {
            bar = bar.with_adjuster(gauge.unit_label());
        }
        bar.font = self.settings().bar_font;
        bar
    }

    /// Updates the layout to the output's logical size and configures its windows.
    #[expect(
        clippy::float_arithmetic,
        reason = "reserve the bar in logical output coordinates"
    )]
    pub fn fill_output(&mut self) {
        use tehuti_core::layout::{OutputGeometry, Rect};
        self.stop_stale_captures();
        if let Some(output) = self.output.as_ref()
            && let Some(scale) =
                core::num::NonZeroU32::new(output.current_scale().integer_scale().unsigned_abs())
        {
            let _rejection = self.dispatch(DispatchInput::DisplayScale(scale));
        }
        let size = self.output.as_ref().and_then(|output| {
            output.current_mode().map(|mode| {
                mode.size
                    .to_f64()
                    .to_logical(output.current_scale().fractional_scale())
            })
        });
        let area = size.map_or(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 1280.0,
                height: 720.0,
            },
            |size| Rect {
                x: 0.0,
                y: 0.0,
                width: size.w,
                height: size.h,
            },
        );
        let geometry = OutputGeometry {
            area,
            usable: Rect {
                height: (area.height
                    - f64::from(tehuti_core::bar::HEIGHT)
                    - f64::from(self.keyboard_reserved))
                .max(1.0),
                ..area
            },
        };
        let result = self.placement.resize(geometry);
        if let Err(error) = result {
            tracing::warn!(%error, "output layout failed");
        }
        self.place_layout();
    }

    /// Writes the layout before and after a change to the session log.
    fn log_layout(&mut self) {
        let change = self
            .placement
            .observe(|window| window.toplevel().and_then(toplevel_app_id));
        if let Some(change) = change {
            tracing::info!(
                before = change.before.as_deref().unwrap_or("none"),
                after = %change.after,
                "layout changed"
            );
        }
    }

    fn log_window_size(
        &self,
        window: &LayoutWindow,
        old: smithay::utils::Size<i32, smithay::utils::Logical>,
        new: smithay::utils::Size<i32, smithay::utils::Logical>,
        source: &str,
    ) {
        if old == new {
            return;
        }
        let Some(toplevel) = window.toplevel() else {
            return;
        };
        let (app_id, title) = smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
            let attributes = states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()?;
            let attributes = attributes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Some((
                attributes.app_id.clone()?,
                attributes.title.clone().unwrap_or_default(),
            ))
        })
        .unwrap_or_default();
        if tehuti_core::own_context(self.contexts(), &app_id, &title)
            .is_some_and(tehuti_protocol::Context::log_window_size)
        {
            tracing::info!(
                app_id = %app_id,
                old_width = old.w,
                old_height = old.h,
                new_width = new.w,
                new_height = new.h,
                source,
                "window size changed"
            );
        }
    }

    /// Places every window and sends each the configure its tile asks for.
    fn place_layout(&mut self) {
        self.place_windows(true);
    }

    fn place_windows(&mut self, configure: bool) {
        let snapshot = self.placement.snapshot();
        self.workspace_feedback.update(&snapshot, self.clock_elapsed());
        self.log_layout();
        let mut configured = Vec::new();
        for placed in self
            .placement
            .placed(|window| f64::from(window.client_geometry().size.w))
        {
            let window = placed.window;
            if self.desktop_shown() {
                self.space.unmap_elem(window);
                continue;
            }
            if let Some(position) = placed.helper_position {
                if let Some(size) = Self::place_helper(
                    &mut self.space,
                    self.output.as_ref(),
                    window,
                    position,
                    placed.focused,
                    configure,
                ) {
                    configured.push((placed.identity, size));
                }
                continue;
            }
            let Some((tile, border)) = placed.tile.as_ref() else {
                self.space.unmap_elem(window);
                continue;
            };
            let location = self.size_layout_window(window, tile, *border, configure);
            self.space.map_element(window.clone(), location, placed.focused);
            // Space only reports output entry once a buffer gives the window a
            // view. Clients such as mpv size their first buffer from the output
            // scale they learn on entry, so announce it before the first
            // configure instead of after the first (wrongly scaled) frame.
            if let (Some(output), Some(toplevel)) = (&self.output, window.toplevel()) {
                output.enter(toplevel.wl_surface());
                Self::announce_scale(output, toplevel.wl_surface());
            }
            if configure
                && let Some(toplevel) = window.toplevel()
                && let Some(size) = Self::configure_layout_window(toplevel, tile, placed.focused)
            {
                configured.push((placed.identity, size));
            }
        }
        for (identity, size) in configured {
            self.observe_window_configured(identity, size);
        }
        self.raise_popup_owners();
        self.sync_window_focus();
        self.update_window_dimming();
    }

    fn commit_buffer_and_popups(&mut self, surface: &WlSurface) {
        let was_shown = self.popup_shown(surface);
        on_commit_buffer_handler::<Self>(surface);
        self.popups.commit(surface);
        if self.popup_shown(surface) != was_shown {
            self.place_windows(false);
        }
    }

    fn popup_shown(&self, surface: &WlSurface) -> Option<bool> {
        let _popup = self.popups.find_popup(surface)?;
        Some(
            smithay::backend::renderer::utils::with_renderer_surface_state(surface, |state| {
                state.buffer().is_some()
            })
            .unwrap_or(false),
        )
    }

    fn raise_popup_owners(&mut self) {
        let owners: Vec<LayoutWindow> = self
            .space
            .elements()
            .filter(|window| window.has_popups())
            .cloned()
            .collect();
        for window in &owners {
            self.space.raise_element(window, false);
        }
    }

    fn size_layout_window(
        &self,
        window: &LayoutWindow,
        tile: &tehuti_core::layout::TileView,
        border: f64,
        configure: bool,
    ) -> smithay::utils::Point<i32, smithay::utils::Logical> {
        let old_size = window.layout_size();
        window.set_size(window.toplevel().and_then(fixed_size).unwrap_or_else(|| {
            smithay::utils::Size::<f64, smithay::utils::Logical>::from((
                tile.requested_client.width,
                tile.requested_client.height,
            ))
            .to_i32_round()
        }));
        self.log_window_size(
            window,
            old_size,
            window.layout_size(),
            if configure {
                "compositor configure"
            } else {
                "commit placement"
            },
        );
        let client_size = if window.mapped() {
            window.client_geometry().size
        } else {
            window.layout_size()
        };
        let placement = tile.place_client(
            tehuti_core::layout::Size {
                width: f64::from(client_size.w),
                height: f64::from(client_size.h),
            },
            border,
        );
        smithay::utils::Point::<f64, smithay::utils::Logical>::from((placement.x, placement.y)).to_i32_round()
    }

    fn place_helper(
        space: &mut smithay::desktop::Space<LayoutWindow>,
        output: Option<&Output>,
        window: &LayoutWindow,
        position: (f64, f64),
        focused: bool,
        configure: bool,
    ) -> Option<crate::ctl::Size> {
        space.map_element(
            window.clone(),
            smithay::utils::Point::<f64, smithay::utils::Logical>::from(position).to_i32_round(),
            focused,
        );
        if let Some(toplevel) = window.toplevel() {
            if let Some(output) = output {
                output.enter(toplevel.wl_surface());
                Self::announce_scale(output, toplevel.wl_surface());
            }
            toplevel.with_pending_state(|pending| {
                pending.size = None;
                pending.states = smithay::wayland::shell::xdg::ToplevelStateSet::default();
                if focused {
                    let _changed = pending.states.set(xdg_toplevel::State::Activated);
                }
            });
            if configure && toplevel.is_initial_configure_sent() {
                let size = Self::configured_size(toplevel);
                if toplevel.send_pending_configure().is_some() {
                    return Some(size);
                }
            }
        }
        None
    }

    fn configure_layout_window(
        toplevel: &ToplevelSurface,
        tile: &tehuti_core::layout::TileView,
        focused: bool,
    ) -> Option<crate::ctl::Size> {
        Self::set_layout_state(toplevel, tile, focused);
        if toplevel.is_initial_configure_sent() {
            let size = Self::configured_size(toplevel);
            if toplevel.send_pending_configure().is_some() {
                return Some(size);
            }
        }
        None
    }

    fn toplevel_label(surface: &WlSurface) -> (Option<String>, Option<String>) {
        smithay::wayland::compositor::with_states(surface, |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                .and_then(|data| {
                    data.lock()
                        .ok()
                        .map(|attributes| (attributes.app_id.clone(), attributes.title.clone()))
                })
        })
        .unwrap_or((None, None))
    }

    fn configured_size(toplevel: &ToplevelSurface) -> crate::ctl::Size {
        let size = toplevel
            .with_pending_state(|pending| pending.size)
            .unwrap_or_default();
        crate::ctl::Size {
            width: size.w,
            height: size.h,
        }
    }

    fn send_toplevel_configure(&mut self, toplevel: &ToplevelSurface) {
        let size = Self::configured_size(toplevel);
        let _serial = toplevel.send_configure();
        if let Some(identity) = self.placement.identity(toplevel.wl_surface()) {
            self.observe_window_configured(identity, size);
        }
    }

    fn record_committed_size(
        &mut self,
        root: &WlSurface,
        window: &LayoutWindow,
        previous: smithay::utils::Size<i32, smithay::utils::Logical>,
        current: smithay::utils::Size<i32, smithay::utils::Logical>,
    ) {
        self.log_window_size(window, previous, current, "client commit");
        if previous != current
            && let Some(identity) = self.placement.identity(root)
        {
            self.observe_window_committed(
                identity,
                crate::ctl::Size {
                    width: current.w,
                    height: current.h,
                },
            );
        }
    }

    /// Writes a tile's size and states into the pending configure.
    ///
    /// Every tile that is not fullscreen is tiled on all four edges, so clients
    /// take the size they are given instead of choosing their own.
    fn set_layout_state(toplevel: &ToplevelSurface, tile: &tehuti_core::layout::TileView, focused: bool) {
        let tiled = !tile.fullscreen_requested;
        if !tiled {
            // Fullscreen ends the maximize request for good.
            set_maximize_request(toplevel, false);
        }
        let maximized = tiled && maximize_requested(toplevel);
        let size = fixed_size(toplevel);
        toplevel.with_pending_state(|pending| {
            pending.size = Some(size.unwrap_or_else(|| {
                smithay::utils::Size::<f64, smithay::utils::Logical>::from((
                    tile.requested_client.width,
                    tile.requested_client.height,
                ))
                .to_i32_round()
            }));
            for (state, enabled) in [
                (xdg_toplevel::State::Fullscreen, tile.fullscreen_requested),
                (xdg_toplevel::State::Activated, focused),
                (xdg_toplevel::State::TiledLeft, tiled),
                (xdg_toplevel::State::TiledRight, tiled),
                (xdg_toplevel::State::TiledTop, tiled),
                (xdg_toplevel::State::TiledBottom, tiled),
            ] {
                if enabled {
                    let _changed = pending.states.set(state);
                } else {
                    let _changed = pending.states.unset(state);
                }
            }
            write_maximized(pending, maximized);
        });
    }

    /// Answers a client's maximize or fullscreen request with exactly one configure.
    ///
    /// Fullscreen requests go through the layout; maximize requests keep the
    /// tile and only hear its current size and states.
    fn answer_state_request(
        &mut self,
        surface: &ToplevelSurface,
        fullscreen: Option<bool>,
        maximized: Option<bool>,
    ) {
        let mapped = self.placement.window(surface.wl_surface()).is_some();
        if let Some(maximized) = maximized {
            set_maximize_request(surface, maximized);
            // A window without a tile yet hears it in the configure this triggers.
            surface.with_pending_state(|pending| write_maximized(pending, maximized));
        }
        if let Some(fullscreen) = fullscreen
            && let Err(error) = self.placement.fullscreen(surface.wl_surface(), fullscreen)
        {
            tracing::warn!(%error, "fullscreen request failed");
        }
        if !mapped {
            return;
        }
        if let Some(placed) = self
            .placement
            .placed(|_| 0.0)
            .iter()
            .find(|placed| placed.key == surface.wl_surface())
            && let Some((tile, _)) = &placed.tile
        {
            Self::set_layout_state(surface, tile, placed.focused);
        }
        if surface.has_pending_changes() || Self::awaits_answer(surface) {
            self.send_toplevel_configure(surface);
        }
        self.place_layout();
    }

    fn report_fixed_width(&mut self, root: &WlSurface, window: &LayoutWindow) {
        let width = window.client_geometry().size.w;
        if window.toplevel().and_then(fixed_size).is_some()
            && width > 0
            && let Err(error) = self.placement.report_client_width(root, f64::from(width))
        {
            tracing::warn!(%error, "client width report failed");
        }
    }

    /// Sends the tile configure again after a client commits a new size that
    /// is not its tile, so an oversized client is asked back.
    ///
    /// Skipped while a configure awaits its ack: that one already asks, and a
    /// client that answers every configure with a new size would never settle.
    fn ask_back_to_tile(&mut self, root: &WlSurface, window: &LayoutWindow) {
        let Some(toplevel) = window.toplevel() else {
            return;
        };
        if !toplevel.is_initial_configure_sent()
            || window.client_geometry().size == window.layout_size()
            || !Self::awaits_answer(toplevel)
        {
            return;
        }
        let target = self
            .placement
            .placed(|_| 0.0)
            .iter()
            .find(|placed| placed.key == root)
            .and_then(|placed| {
                placed
                    .tile
                    .as_ref()
                    .map(|(tile, _)| (tile.clone(), placed.focused))
            });
        if let Some((tile, focused)) = target {
            Self::set_layout_state(toplevel, &tile, focused);
            self.send_toplevel_configure(toplevel);
        }
    }

    /// A request that changes nothing still deserves one configure, unless the
    /// client has yet to acknowledge one: a client that re-asks after every
    /// configure would otherwise loop forever.
    fn awaits_answer(surface: &ToplevelSurface) -> bool {
        surface.is_initial_configure_sent()
            && smithay::wayland::compositor::with_states(surface.wl_surface(), |states| {
                states
                    .data_map
                    .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                    .is_some_and(|data| {
                        data.lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .pending_configures()
                            .is_empty()
                    })
            })
    }

    fn remove_layout_window(&mut self, key: &WlSurface) {
        self.finish_close(key);
        if self.placement.focused() == Some(key) {
            self.dispatch.close_keyboard();
            self.finish_control_keyboard();
        }
        let identity = self.placement.identity(key);
        if let Some(window) = self.placement.unmap(key) {
            if let Some(identity) = identity {
                let (app_id, title) = window.toplevel().map_or((None, None), |toplevel| {
                    Self::toplevel_label(toplevel.wl_surface())
                });
                self.observe_window_removed(identity, app_id, title);
            }
            self.space.unmap_elem(&window);
            self.place_layout();
        }
    }

    fn launch_application(&mut self, desktop_entry: &tehuti_protocol::Text) {
        let entry = desktop_entry.as_str();
        let installed = self.launcher.installed().iter().any(|name| name == entry);
        if !installed
            || !self
                .launcher
                .launch_application(entry, self.launch_socket.as_deref())
        {
            self.show_launch_failure();
        }
    }

    /// Launches every saved application and remembers where each window goes; the windows
    /// are placed as they open, whatever their order; the window that had focus gets it back
    /// once the last launch has opened.
    pub fn begin_session_restore(&mut self, saved: &crate::session_restore::Saved) {
        if !matches!(self.session_restore, SessionRestore::Ready) {
            return;
        }
        let installed = self.launcher.installed();
        let now = self.clock_now();
        let socket = self.launch_socket.clone();
        let launcher = &mut self.launcher;
        let focus_at_start = self.placement.focused();
        let placements =
            crate::session_restore::Placements::begin(saved, now, focus_at_start, |token, window| {
                if AppIdentity::new(&window.app_id).find_in(&installed).is_none() {
                    tracing::warn!(app_id = %window.app_id, "restore skipped: no desktop entry");
                    return false;
                }
                let started = launcher.launch_restored(window, socket.as_deref(), token);
                if !started {
                    tracing::warn!(app_id = %window.app_id, "restore launch failed");
                }
                started
            });
        self.session_restore = SessionRestore::Running(Box::new(placements));
    }

    /// The restorable windows now open, for the clean-exit save.
    #[must_use]
    pub fn session_to_save(&self) -> crate::session_restore::Saved {
        let apps: std::collections::HashMap<_, _> = self
            .placement
            .placed(|_| 0.0)
            .into_iter()
            .filter_map(|placed| {
                let app_id = placed.window.toplevel().and_then(toplevel_app_id)?;
                let terminal = placed.window.toplevel().and_then(|surface| {
                    crate::window_context::terminal_session(surface.wl_surface(), &self.display)
                });
                Some((placed.identity, (app_id, terminal)))
            })
            .collect();
        crate::session_restore::Saved::capture_with_terminals(
            &self.placement.snapshot(),
            |window| apps.get(&window.0).map(|(app_id, _)| app_id.clone()),
            |window| apps.get(&window.0).and_then(|(_, terminal)| terminal.clone()),
            &self.launcher.installed(),
        )
    }

    pub fn set_launch_socket(&mut self, socket: std::ffi::OsString) {
        self.launch_socket = Some(socket);
    }

    fn show_launch_failure(&mut self) {
        self.launcher.launch_failed();
        self.notice_text = Some("APPLICATION UNAVAILABLE".into());
        self.notice_until = self.clock_now().checked_add(core::time::Duration::from_secs(3));
    }

    fn poll_launchers(&mut self) {
        let now = Instant::now();
        let failures = self.launcher.poll(now);
        let summary = crate::launch::Failure::summary(&failures);
        if failures.iter().any(|failure| !failure.early) {
            self.show_launch_failure();
        }
        if let Some(text) = summary {
            self.launcher.launch_failed();
            self.show_notice(&text);
        }
    }

    fn save_destination(&mut self, name: &str) {
        let (app_id, title) = self.focused_window_label();
        let Some(app_id) = app_id else {
            self.show_notice("NO FOCUSED WINDOW");
            return;
        };
        let window = crate::destinations::Window {
            identity: 0,
            app_id,
            title: title.unwrap_or_default(),
            chip: String::new(),
        };
        match crate::destinations::save(&self.launcher.paths().config, name, &window) {
            Ok(()) => {
                self.rebuild_destinations();
                self.show_notice("DESTINATION SAVED");
            }
            Err(error) => {
                tracing::warn!(%error, "destination save failed");
                self.show_notice("DESTINATION SAVE FAILED");
            }
        }
    }

    fn sync_destination_windows(&mut self) {
        let snapshot = self.placement.snapshot();
        self.launcher.update_workspaces(&snapshot);
        let windows: Vec<_> = self
            .placement
            .placed(|_| 0.0)
            .iter()
            .filter_map(|placed| {
                if placed.helper {
                    return None;
                }
                let window = placed.window;
                let toplevel = window.toplevel()?;
                smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
                    let attributes = states
                        .data_map
                        .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()?;
                    let attributes = attributes
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let chip = self.window_chip(attributes.app_id.as_deref(), attributes.title.as_deref());
                    Some(crate::destinations::Window {
                        identity: placed.identity,
                        app_id: attributes.app_id.clone().unwrap_or_default(),
                        title: attributes.title.clone().unwrap_or_default(),
                        chip,
                    })
                })
            })
            .collect();
        if self.launcher.update_windows(windows) {
            self.refresh_speech_vocabulary();
        }
    }

    fn sync_keyboard_layout(&mut self, focus: Option<&WlSurface>) {
        if self.context_layouts.settled() {
            return;
        }
        let context = focus
            .and_then(|surface| {
                let (app_id, title) = Self::toplevel_label(surface);
                self.window_context(surface, app_id.as_deref(), title.as_deref())
            })
            .cloned();
        let Some(keymap) = self.context_layouts.select(context.as_ref()) else {
            return;
        };
        if let Err(error) = self.set_keymap(&keymap) {
            tracing::warn!(%error, "could not install keyboard layout");
        }
    }

    fn window_context(
        &self,
        surface: &WlSurface,
        app_id: Option<&str>,
        title: Option<&str>,
    ) -> Option<&tehuti_protocol::Context> {
        if let Some(context) = app_id
            .and_then(|app_id| tehuti_core::own_context(self.contexts(), app_id, title.unwrap_or_default()))
        {
            return Some(context);
        }
        let windows = self
            .placement
            .windows()
            .filter_map(|window| window.toplevel().map(|toplevel| toplevel.wl_surface().clone()))
            .collect::<Vec<_>>();
        crate::window_context::ancestors(surface, &windows, &self.display)
            .iter()
            .find_map(|ancestor| tehuti_core::untitled_context(self.contexts(), ancestor))
    }

    fn sync_window_focus(&mut self) {
        self.sync_destination_windows();
        let focus = (!self.desktop_shown())
            .then(|| self.placement.focused().cloned())
            .flatten();
        let previous = self.keyboard.current_focus();
        let had_focus = previous.is_some();
        if previous != focus || self.window_focus.is_none() {
            self.sync_keyboard_layout(focus.as_ref());
        }
        self.keyboard
            .clone()
            .set_focus(self, focus.clone(), SERIAL_COUNTER.next_serial());
        // https://docs.rs/smithay/0.7.0/src/smithay/input/keyboard/mod.rs.html#1364 omits focus_changed on None.
        if had_focus && focus.is_none() {
            let seat = self.seat.clone();
            self.focus_changed(&seat, None);
        }
        self.flush_focus_change();
        if let Some(window) = focus
            .as_ref()
            .and_then(|surface| self.window_for_root(surface))
            .cloned()
        {
            if let Some(toplevel) = window.toplevel() {
                self.update_focus(toplevel);
            }
        } else if let Some((surface, app_id)) = self.window_focus.take() {
            tracing::debug!(
                ?app_id,
                windows = ?self.launcher.windows(),
                "focus left every window"
            );
            if !self.pad_passthrough() {
                self.dispatch.core_mut().set_context_ancestors(None, Vec::new());
            }
            self.unfocused_window = Some(smithay::reexports::wayland_server::Resource::downgrade(&surface));
            self.dispatch.core_mut().set_window_focused(false);
            self.handle(&Event::Focus {
                app_id: None,
                title: String::new(),
            });
        }
    }

    fn update_focus(&mut self, surface: &ToplevelSurface) {
        if let Some(event) = self.focus_event(surface) {
            if let Event::Focus { app_id, .. } = &event {
                let focus = (surface.wl_surface().clone(), app_id.clone());
                if self.window_focus.as_ref() == Some(&focus) {
                    return;
                }
                self.window_focus = Some(focus);
                self.unfocused_window = None;
                let windows = self
                    .placement
                    .windows()
                    .filter_map(|window| window.toplevel().map(|toplevel| toplevel.wl_surface().clone()))
                    .collect::<Vec<_>>();
                let ancestors =
                    crate::window_context::ancestors(surface.wl_surface(), &windows, &self.display);
                self.dispatch
                    .core_mut()
                    .set_context_ancestors(app_id.clone(), ancestors);
            }
            self.dispatch.core_mut().set_window_focused(true);
            self.handle(&event);
        }
    }

    fn focus_event(&self, surface: &ToplevelSurface) -> Option<Event> {
        if self.keyboard.current_focus().as_ref() != Some(surface.wl_surface()) {
            return None;
        }
        smithay::wayland::compositor::with_states(surface.wl_surface(), |states| {
            let attributes = states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>();
            attributes.map(|attributes| {
                let attributes = attributes
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                Event::Focus {
                    app_id: attributes.app_id.clone(),
                    title: attributes.title.clone().unwrap_or_default(),
                }
            })
        })
    }

    fn window_for_root(&self, root: &WlSurface) -> Option<&LayoutWindow> {
        self.placement.window(root)
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        self.launcher.shutdown();
    }
}

/// The real modifier keys a typed character needs; a mask alone does not reach every client.
fn modifier_keys(modifiers: ModifiersState) -> Vec<&'static str> {
    [
        (modifiers.ctrl, "Control_L"),
        (modifiers.alt, "Alt_L"),
        (modifiers.shift, "Shift_L"),
        (modifiers.logo, "Super_L"),
        (modifiers.iso_level3_shift, "ISO_Level3_Shift"),
    ]
    .into_iter()
    .filter_map(|(held, name)| held.then_some(name))
    .collect()
}

fn text_keys(keymap: &xkb::Keymap) -> std::collections::HashMap<char, (Keycode, ModifiersState)> {
    keys_by_character(keymap, |state, keycode| {
        let text = state.key_get_utf8(keycode);
        let mut characters = text.chars();
        characters.next().filter(|_| characters.next().is_none())
    })
}

/// Characters a layout reaches with a dead key followed by Space (<https://www.x.org/releases/current/doc/libX11/i18n/compose/en_US.UTF-8.html>).
fn dead_text_keys(keymap: &xkb::Keymap) -> std::collections::HashMap<char, (Keycode, ModifiersState)> {
    keys_by_character(keymap, |state, keycode| match state.key_get_one_sym(keycode) {
        xkb::Keysym::dead_tilde => Some('~'),
        xkb::Keysym::dead_circumflex => Some('^'),
        xkb::Keysym::dead_grave => Some('`'),
        xkb::Keysym::dead_acute => Some('\''),
        xkb::Keysym::dead_diaeresis => Some('"'),
        _ => None,
    })
}

fn keys_by_character(
    keymap: &xkb::Keymap,
    character: impl Fn(&xkb::State, Keycode) -> Option<char>,
) -> std::collections::HashMap<char, (Keycode, ModifiersState)> {
    let mut keys = std::collections::HashMap::new();
    let mut state = xkb::State::new(keymap);
    for mask in 0..256 {
        let _changed = state.update_mask(mask, 0, 0, 0, 0, 0);
        let mut modifiers = ModifiersState::default();
        modifiers.update_with(&state);
        for code in keymap.min_keycode().raw()..=keymap.max_keycode().raw() {
            let keycode = Keycode::new(code);
            if let Some(character) = character(&state, keycode) {
                let _entry = keys.entry(character).or_insert((keycode, modifiers));
            }
        }
    }
    keys
}

#[derive(Debug, Default)]
pub struct ClientState {
    compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

impl CompositorHandler for Compositor {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.surfaces
    }

    fn client_compositor_state<'client>(&self, client: &'client Client) -> &'client CompositorClientState {
        static FALLBACK: std::sync::LazyLock<CompositorClientState> =
            std::sync::LazyLock::new(CompositorClientState::default);
        client
            .get_data::<ClientState>()
            .map_or(&*FALLBACK, |data| &data.compositor_state)
    }

    fn new_surface(&mut self, surface: &WlSurface) {
        let _hook = smithay::wayland::compositor::add_pre_commit_hook::<Self, _>(
            surface,
            |state, _display, surface| {
                state.gate_buffer(surface);
            },
        );
        if let Some(output) = &self.output {
            Self::announce_scale(output, surface);
        }
    }

    fn commit(&mut self, surface: &WlSurface) {
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        let previous = self
            .window_for_root(&root)
            .map(|window| (window.client_geometry(), window.mapped()));
        self.commit_buffer_and_popups(surface);
        if let Some(smithay::desktop::PopupKind::Xdg(popup)) = self.popups.find_popup(surface)
            && !popup.is_initial_configure_sent()
            && let Err(error) = popup.send_configure()
        {
            tracing::warn!(%error, "popup configure failed");
        }
        self.popups.cleanup();
        if is_sync_subsurface(surface) {
            return;
        }
        if self.window_for_root(&root).is_none()
            && let Some(toplevel) = self
                .xdg_shell_state
                .toplevel_surfaces()
                .iter()
                .find(|toplevel| toplevel.wl_surface() == &root)
                .cloned()
        {
            self.map_toplevel(toplevel);
        }
        if let Some(window) = self.window_for_root(&root).cloned() {
            if let Some(requested) = requested_size(&root) {
                let old = window.replace_requested_geometry(requested);
                self.log_window_size(&window, old, requested, "client request");
            }
            window.on_commit();
            let geometry = window.client_geometry();
            self.report_fixed_width(&root, &window);
            let previous_size = window.replace_committed_size(geometry.size);
            self.record_committed_size(&root, &window, previous_size, geometry.size);
            let membership_changed = window
                .toplevel()
                .is_some_and(|toplevel| self.update_helper(toplevel));
            window.note_shown();
            if membership_changed {
                self.place_layout();
            } else if previous_size != geometry.size || previous != Some((geometry, window.mapped())) {
                self.place_windows(false);
            }
            if let Some(toplevel) = window.toplevel()
                && !toplevel.is_initial_configure_sent()
            {
                self.send_toplevel_configure(toplevel);
            }
            if previous_size != geometry.size {
                self.ask_back_to_tile(&root, &window);
            }
        }
        self.record_surface_change();
    }
}

fn fixed_size(toplevel: &ToplevelSurface) -> Option<smithay::utils::Size<i32, smithay::utils::Logical>> {
    smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
        let current = *states
            .cached_state
            .get::<smithay::wayland::shell::xdg::SurfaceCachedState>()
            .current();
        (current.min_size.w > 0 && current.min_size.h > 0 && current.min_size == current.max_size)
            .then_some(current.min_size)
    })
}

fn requested_size(root: &WlSurface) -> Option<smithay::utils::Size<i32, smithay::utils::Logical>> {
    smithay::wayland::compositor::with_states(root, |states| {
        states
            .cached_state
            .get::<smithay::wayland::shell::xdg::SurfaceCachedState>()
            .current()
            .geometry
            .map(|geometry| geometry.size)
    })
}

impl FractionalScaleHandler for Compositor {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        if let Some(output) = &self.output {
            Self::announce_scale(output, &surface);
        }
    }
}

impl Compositor {
    /// Tell a surface the output's scale, both as an integer
    /// (`wl_surface.preferred_buffer_scale`) and as `wp_fractional_scale_v1`.
    fn announce_scale(output: &Output, surface: &WlSurface) {
        let scale = output.current_scale();
        smithay::wayland::compositor::with_states(surface, |states| {
            smithay::wayland::compositor::send_surface_state(
                surface,
                states,
                scale.integer_scale(),
                output.current_transform(),
            );
            with_fractional_scale(states, |fractional| {
                fractional.set_preferred_scale(scale.fractional_scale());
            });
        });
    }
}

impl BufferHandler for Compositor {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl ShmHandler for Compositor {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl Compositor {
    fn is_helper(surface: &ToplevelSurface) -> bool {
        let untitled = smithay::wayland::compositor::with_states(surface.wl_surface(), |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                .is_none_or(|data| {
                    data.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .title
                        .as_deref()
                        .is_none_or(str::is_empty)
                })
        });
        untitled
            && smithay::backend::renderer::utils::with_renderer_surface_state(surface.wl_surface(), |state| {
                state.buffer().is_none_or(|buffer| {
                    smithay::backend::renderer::buffer_dimensions(buffer)
                        .is_some_and(|size| size.w <= 64 && size.h <= 64)
                })
            })
            .unwrap_or(true)
    }

    fn update_helper(&mut self, surface: &ToplevelSurface) -> bool {
        let key = surface.wl_surface();
        let helper = Self::is_helper(surface);
        let opening = !helper
            && self.placement.is_helper(key)
            && self
                .window_for_root(key)
                .is_some_and(|window| !window.has_been_shown());
        let changed = if opening {
            self.placement.open_helper(key).map(|()| true)
        } else {
            self.placement.set_helper(key, helper)
        };
        match changed {
            Ok(changed) => changed,
            Err(error) => {
                tracing::warn!(%error, "helper membership failed");
                false
            }
        }
    }

    fn map_toplevel(&mut self, surface: ToplevelSurface) {
        self.fill_output();
        let (app_id, window_title) = Self::toplevel_label(surface.wl_surface());
        let context = self
            .window_context(surface.wl_surface(), app_id.as_deref(), window_title.as_deref())
            .cloned();
        let width = context.as_ref().and_then(|context| self.opening_width(context));
        let context = context.as_ref();
        let mut rules = Self::window_rules(&surface, context, width);
        let key = surface.wl_surface().clone();
        if let SessionRestore::Running(placements) = &mut self.session_restore {
            self.placement.guard_restored_focus(placements);
        }
        let claim = self.claim_restored_place(&surface);
        rules.open_at = claim.map(|claim| self.placement.open_at(claim));
        let window = LayoutWindow::new(Window::new_wayland_window(surface));
        match self.placement.map(key.clone(), window, rules) {
            Ok(()) => {
                let ended_desktop = self.end_desktop_view();
                if let Some(identity) = self.placement.identity(&key) {
                    self.observe_window_added(identity, app_id, window_title);
                }
                let _focus_changed = self.restore_prior_focus();
                self.place_layout();
                if ended_desktop {
                    self.move_pointer();
                }
            }
            Err(error) => tracing::warn!(%error, "window layout failed"),
        }
    }

    /// Focuses the window that had focus before the exit, once the restore has settled.
    fn restore_prior_focus(&mut self) -> bool {
        let before = self.placement.focused().cloned();
        let now = self.clock_now();
        if let SessionRestore::Running(placements) = &mut self.session_restore {
            if let Some(report) = self.placement.finish_restored_focus(placements, now) {
                if report.failed.is_empty() {
                    tracing::info!(restored = report.restored, "session restored");
                } else {
                    tracing::warn!(
                        restored = report.restored,
                        failed = ?report.failed,
                        "session partially restored"
                    );
                }
            }
            if placements.is_empty() {
                self.session_restore = SessionRestore::Finished;
            }
        }
        self.placement.focused() != before.as_ref()
    }

    /// The opening width fraction of a context. A pixel or decimal setting is
    /// converted against the output in front of it and rewritten in the file.
    fn opening_width(&mut self, context: &tehuti_protocol::Context) -> Option<f64> {
        use core::ops::Div;
        use tehuti_protocol::WindowWidth;
        let (raw, screen) = match context.window_width()? {
            WindowWidth::Fraction(value) => return Some(value),
            WindowWidth::Decimal(value) => (value, None),
            WindowWidth::Pixels(pixels) => {
                let screen = self
                    .placement
                    .snapshot()
                    .outputs
                    .first()
                    .map(|output| output.geometry.area.width)
                    .filter(|width| *width >= 1.0)?;
                let screen = tehuti_protocol::whole_pixels(screen);
                (f64::from(pixels).div(f64::from(screen)), Some(screen))
            }
        };
        if raw > 1.0 {
            tracing::error!(
                width = raw,
                "context window width exceeds the screen and is ignored"
            );
            self.show_notice("WINDOW WIDTH IS WIDER THAN THE SCREEN");
            return None;
        }
        let fraction = tehuti_protocol::nearest_fraction(raw);
        if let Some((path, _)) = self.context_files.iter().find(|(_, file)| {
            file.app_id() == context.app_id() && file.title_match() == context.title_match()
        }) && let Err(error) = crate::width_rewrite::rewrite_file(path, fraction, screen)
        {
            tracing::warn!(%error, path = %path.display(), "window width not rewritten");
        }
        Some(tehuti_protocol::fraction_value(fraction))
    }

    fn claim_restored_place(
        &mut self,
        surface: &ToplevelSurface,
    ) -> Option<crate::session_restore::Claim<WlSurface>> {
        let now = self.clock_now();
        let SessionRestore::Running(placements) = &mut self.session_restore else {
            return None;
        };
        let token = crate::window_context::restore_token(surface.wl_surface(), &self.display);
        placements.claim(token, now, surface.wl_surface())
    }

    fn window_rules(
        surface: &ToplevelSurface,
        context: Option<&tehuti_protocol::Context>,
        width: Option<f64>,
    ) -> tehuti_core::layout::WindowRules {
        tehuti_core::layout::WindowRules {
            kind: if Self::is_helper(surface) {
                tehuti_core::layout::WindowKind::Helper
            } else {
                tehuti_core::layout::WindowKind::Ordinary
            },
            open_fullscreen: context.is_some_and(tehuti_protocol::Context::open_fullscreen),
            default_column_width: if fixed_size(surface).is_some() {
                Some(None)
            } else {
                width.map(|width| Some(tehuti_core::layout::PresetSize::Proportion(width)))
            },
            default_window_height: context
                .and_then(tehuti_protocol::Context::window_height)
                .map(tehuti_core::layout::PresetSize::Proportion),
            ..Default::default()
        }
    }
}

impl XdgShellHandler for Compositor {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        self.new_role_surface = Some(surface.wl_surface().clone());
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.answer_state_request(&surface, None, Some(true));
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.answer_state_request(&surface, None, Some(false));
    }

    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        _output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        self.answer_state_request(&surface, Some(true), None);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.answer_state_request(&surface, Some(false), None);
    }

    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        if self.keyboard.current_focus().as_ref() == Some(surface.wl_surface()) {
            self.sync_keyboard_layout(Some(surface.wl_surface()));
        }
        self.note_window_opened(toplevel_app_id(&surface).as_deref());
        self.sync_destination_windows();
        self.update_focus(&surface);
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        if self.update_helper(&surface) {
            self.place_layout();
        }
        self.sync_destination_windows();
        if let Some(Event::Focus { app_id, title }) = self.focus_event(&surface) {
            self.sync_keyboard_layout(Some(surface.wl_surface()));
            self.focused_title_changed(app_id, title);
        }
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.note_window_closed(&surface);
        let closing = Some(surface.wl_surface());
        if self.window_focus.as_ref().map(|(focused, _)| focused) == closing
            || self
                .unfocused_window
                .as_ref()
                .and_then(|weak| weak.upgrade().ok())
                .as_ref()
                == closing
        {
            self.unfocused_window = None;
            let _rejection = self.dispatch(DispatchInput::FocusedWindowClosed);
        }
        self.remove_layout_window(surface.wl_surface());
    }

    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        self.new_role_surface = Some(surface.wl_surface().clone());
        self.place_popup(&surface, positioner);
        if let Err(error) = self.popups.track_popup(smithay::desktop::PopupKind::Xdg(surface)) {
            tracing::warn!(%error, "popup tracking failed");
        }
    }

    fn popup_destroyed(&mut self, _surface: PopupSurface) {
        self.place_windows(false);
    }

    /// The initial commit is the cut-off for `invalid_grab`: <https://wayland.app/protocols/xdg-shell#xdg_popup:enum:error>
    fn grab(&mut self, surface: PopupSurface, _seat: WlSeat, _serial: Serial) {
        use smithay::reexports::wayland_server::Resource as _;
        let committed = smithay::wayland::compositor::with_states(surface.wl_surface(), |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::xdg::XdgPopupSurfaceData>()
                .and_then(|data| data.lock().ok().map(|attributes| attributes.committed))
                .unwrap_or(false)
        });
        if committed {
            surface.xdg_popup().post_error(
                smithay::reexports::wayland_protocols::xdg::shell::server::xdg_popup::Error::InvalidGrab,
                "xdg_popup.grab after the popup's initial commit",
            );
        }
    }

    /// GTK4 freezes until it gets `repositioned`: <https://wayland.app/protocols/xdg-shell#xdg_popup:request:reposition>
    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        self.place_popup(&surface, positioner);
        if surface.is_initial_configure_sent() {
            let _serial = surface.send_repositioned(token);
        }
    }
}

impl Compositor {
    /// Constrained like a new popup: <https://wayland.app/protocols/xdg-shell#xdg_positioner:enum:constraint_adjustment>
    fn place_popup(&self, surface: &PopupSurface, positioner: PositionerState) {
        let geometry = self.popup_target(surface).map_or_else(
            || positioner.get_geometry(),
            |target| positioner.get_unconstrained_geometry(target),
        );
        surface.with_pending_state(|pending| {
            pending.geometry = geometry;
            pending.positioner = positioner;
        });
    }

    fn popup_target(
        &self,
        surface: &PopupSurface,
    ) -> Option<smithay::utils::Rectangle<i32, smithay::utils::Logical>> {
        let popup = smithay::desktop::PopupKind::Xdg(surface.clone());
        let root = smithay::desktop::find_popup_root_surface(&popup).ok()?;
        let window = self.window_for_root(&root)?;
        let window_location = self.space.element_location(window)?;
        let parent = smithay::desktop::get_popup_toplevel_coords(&popup);
        let mut target = self.space.output_geometry(self.output.as_ref()?)?;
        target.loc.x = target
            .loc
            .x
            .saturating_sub(window_location.x)
            .saturating_sub(parent.x);
        target.loc.y = target
            .loc
            .y
            .saturating_sub(window_location.y)
            .saturating_sub(parent.y);
        Some(target)
    }
}

impl Compositor {
    /// Applies the decorations setting (default `none`). With [`Decorations::None`](crate::decorations::Decorations::None)
    /// it advertises `zxdg_decoration_manager_v1` and answers every toplevel with server-side mode,
    /// so clients drop their title bars; Tehuti draws none. With `Client` no global is advertised.
    pub fn set_decorations(&mut self, decorations: crate::decorations::Decorations) {
        if decorations == crate::decorations::Decorations::None && self.decoration_state.is_none() {
            self.decoration_state = Some(crate::registry::create_decoration_global(&self.display));
        }
    }
}

#[cfg(not(target_arch = "x86"))]
#[expect(
    clippy::float_arithmetic,
    reason = "linear colour fade over validated duration"
)]
fn dimmed_brightness(strength: f32, progress: f32) -> f32 {
    (1.0 - strength).mul_add(-progress, 1.0)
}

#[cfg(target_arch = "x86")]
#[expect(
    clippy::float_arithmetic,
    clippy::suboptimal_flops,
    reason = "32-bit x86 CPUs without FMA otherwise call software fmaf"
)]
fn dimmed_brightness(strength: f32, progress: f32) -> f32 {
    1.0 - (1.0 - strength) * progress
}

impl Compositor {
    fn configure_server_side(&mut self, toplevel: &ToplevelSurface) {
        toplevel.with_pending_state(|state| state.decoration_mode = Some(DecorationMode::ServerSide));
        if toplevel.is_initial_configure_sent() {
            self.send_toplevel_configure(toplevel);
        }
    }
}

impl XdgDecorationHandler for Compositor {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        self.configure_server_side(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        self.configure_server_side(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.configure_server_side(&toplevel);
    }
}

impl SeatHandler for Compositor {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        tracing::debug!(target: "pad_latency", stage = "window_focus", at_us = crate::controller::timestamp_us(std::time::SystemTime::now()));
        let client = focused.and_then(smithay::reexports::wayland_server::Resource::client);
        set_data_device_focus(&self.display, seat, client.clone());
        set_primary_focus(&self.display, seat, client);
        self.text_input.focus(focused);
        self.taps.focus_changed();
        // smithay holds the keyboard lock here; a dispatch can relayout and call
        // `set_focus` again, which deadlocks. Defer it until the lock is released.
        self.focus_change_dispatch = Some(DispatchInput::TextField {
            active: false,
            changed: false,
            kind: tehuti_core::keyboard::FieldKind::Normal,
        });
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, _image: CursorImageStatus) {}
}

impl SelectionHandler for Compositor {
    type SelectionUserData = ();

    fn new_selection(&mut self, ty: SelectionTarget, source: Option<SelectionSource>, _seat: Seat<Self>) {
        if ty == SelectionTarget::Primary {
            self.primary_selection_source = source.and_then(|_| self.pending_primary_source.take());
        }
    }
}

impl DataDeviceHandler for Compositor {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl PrimarySelectionHandler for Compositor {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}

impl ext_data_control::DataControlHandler for Compositor {
    fn data_control_state(&self) -> &ext_data_control::DataControlState {
        &self.ext_data_control
    }
}

impl wlr_data_control::DataControlHandler for Compositor {
    fn data_control_state(&self) -> &wlr_data_control::DataControlState {
        &self.wlr_data_control
    }
}

impl ClientDndGrabHandler for Compositor {}
impl ServerDndGrabHandler for Compositor {}
impl OutputHandler for Compositor {}

delegate_compositor!(Compositor);
delegate_shm!(Compositor);
delegate_viewporter!(Compositor);
delegate_fractional_scale!(Compositor);
smithay::reexports::wayland_server::delegate_global_dispatch!(Compositor: [XdgWmBase: ()] => XdgShellState);
smithay::reexports::wayland_server::delegate_dispatch!(Compositor: [XdgWmBase: smithay::wayland::shell::xdg::XdgWmBaseUserData] => XdgShellState);
smithay::reexports::wayland_server::delegate_dispatch!(Compositor: [smithay::reexports::wayland_protocols::xdg::shell::server::xdg_positioner::XdgPositioner: smithay::wayland::shell::xdg::XdgPositionerUserData] => XdgShellState);
smithay::reexports::wayland_server::delegate_dispatch!(Compositor: [smithay::reexports::wayland_protocols::xdg::shell::server::xdg_popup::XdgPopup: smithay::wayland::shell::xdg::XdgShellSurfaceUserData] => XdgShellState);
smithay::reexports::wayland_server::delegate_dispatch!(Compositor: [smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::XdgToplevel: smithay::wayland::shell::xdg::XdgShellSurfaceUserData] => XdgShellState);

/// Smithay posts `xdg_wm_base.invalid_surface_state` for an unknown serial, where xdg-shell requires `xdg_surface.invalid_serial`: <https://wayland.app/protocols/xdg-shell#xdg_surface:request:ack_configure>
impl
    smithay::reexports::wayland_server::Dispatch<XdgSurface, smithay::wayland::shell::xdg::XdgSurfaceUserData>
    for Compositor
{
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &XdgSurface,
        request: xdg_surface::Request,
        data: &smithay::wayland::shell::xdg::XdgSurfaceUserData,
        display: &DisplayHandle,
        data_init: &mut smithay::reexports::wayland_server::DataInit<'_, Self>,
    ) {
        use smithay::reexports::wayland_server::Resource as _;
        let creates_role = matches!(
            request,
            xdg_surface::Request::GetToplevel { .. } | xdg_surface::Request::GetPopup { .. }
        );
        if let xdg_surface::Request::AckConfigure { serial } = request
            && let Some(surface) = state.xdg_role_surfaces.get(&resource.id())
            && !configure_pending(surface, Serial::from(serial))
        {
            resource.post_error(
                xdg_surface::Error::InvalidSerial,
                format!("xdg_surface.ack_configure of serial {serial}, which was never sent"),
            );
            return;
        }
        state.new_role_surface = None;
        XdgShellState::request(state, client, resource, request, data, display, data_init);
        if creates_role && let Some(surface) = state.new_role_surface.take() {
            let _previous = state.xdg_role_surfaces.insert(resource.id(), surface);
        }
    }

    fn destroyed(
        state: &mut Self,
        client: ClientId,
        resource: &XdgSurface,
        data: &smithay::wayland::shell::xdg::XdgSurfaceUserData,
    ) {
        use smithay::reexports::wayland_server::Resource as _;
        let _surface = state.xdg_role_surfaces.remove(&resource.id());
        <XdgShellState as smithay::reexports::wayland_server::Dispatch<
            XdgSurface,
            smithay::wayland::shell::xdg::XdgSurfaceUserData,
            Self,
        >>::destroyed(state, client, resource, data);
    }
}

fn bar_agents() -> Vec<String> {
    vec!["Claude".into(), "Codex".into()]
}

fn configure_pending(surface: &WlSurface, serial: Serial) -> bool {
    smithay::wayland::compositor::with_states(surface, |states| {
        let toplevel = states
            .data_map
            .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
            .and_then(|data| {
                data.lock().ok().map(|attributes| {
                    attributes
                        .pending_configures()
                        .iter()
                        .any(|configure| configure.serial == serial)
                })
            });
        let popup = states
            .data_map
            .get::<smithay::wayland::shell::xdg::XdgPopupSurfaceData>()
            .and_then(|data| {
                data.lock().ok().map(|attributes| {
                    attributes
                        .pending_configures()
                        .iter()
                        .any(|configure| configure.serial == serial)
                })
            });
        toplevel.or(popup).unwrap_or(true)
    })
}
delegate_xdg_decoration!(Compositor);
delegate_seat!(Compositor);
delegate_data_device!(Compositor);
delegate_ext_data_control!(Compositor);
delegate_data_control!(Compositor);
smithay::reexports::wayland_server::delegate_global_dispatch!(Compositor: [
    ZwpPrimarySelectionDeviceManagerV1: PrimaryDeviceManagerGlobalData
] => PrimarySelectionState);
smithay::reexports::wayland_server::delegate_dispatch!(Compositor: [
    ZwpPrimarySelectionDeviceManagerV1: ()
] => PrimarySelectionState);

impl smithay::reexports::wayland_server::Dispatch<ZwpPrimarySelectionDeviceV1, PrimaryDeviceUserData>
    for Compositor
{
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &ZwpPrimarySelectionDeviceV1,
        request: zwp_primary_selection_device_v1::Request,
        data: &PrimaryDeviceUserData,
        display: &DisplayHandle,
        data_init: &mut smithay::reexports::wayland_server::DataInit<'_, Self>,
    ) {
        use smithay::reexports::wayland_server::Resource;
        if let zwp_primary_selection_device_v1::Request::SetSelection { ref source, .. } = request {
            state.pending_primary_source = source.as_ref().map(Resource::id);
        }
        <PrimarySelectionState as smithay::reexports::wayland_server::Dispatch<
            ZwpPrimarySelectionDeviceV1,
            PrimaryDeviceUserData,
            Self,
        >>::request(state, client, resource, request, data, display, data_init);
        state.pending_primary_source = None;
    }

    fn destroyed(
        state: &mut Self,
        client: ClientId,
        resource: &ZwpPrimarySelectionDeviceV1,
        data: &PrimaryDeviceUserData,
    ) {
        <PrimarySelectionState as smithay::reexports::wayland_server::Dispatch<
            ZwpPrimarySelectionDeviceV1,
            PrimaryDeviceUserData,
            Self,
        >>::destroyed(state, client, resource, data);
    }
}

/// Smithay tracks source liveness lazily, so clearing on destroy tells the focused client immediately: <https://wayland.app/protocols/primary-selection-unstable-v1#zwp_primary_selection_device_v1:event:selection>
impl smithay::reexports::wayland_server::Dispatch<ZwpPrimarySelectionSourceV1, PrimarySourceUserData>
    for Compositor
{
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &ZwpPrimarySelectionSourceV1,
        request: zwp_primary_selection_source_v1::Request,
        data: &PrimarySourceUserData,
        display: &DisplayHandle,
        data_init: &mut smithay::reexports::wayland_server::DataInit<'_, Self>,
    ) {
        <PrimarySelectionState as smithay::reexports::wayland_server::Dispatch<
            ZwpPrimarySelectionSourceV1,
            PrimarySourceUserData,
            Self,
        >>::request(state, client, resource, request, data, display, data_init);
    }

    fn destroyed(
        state: &mut Self,
        client: ClientId,
        resource: &ZwpPrimarySelectionSourceV1,
        data: &PrimarySourceUserData,
    ) {
        use smithay::reexports::wayland_server::Resource as _;
        <PrimarySelectionState as smithay::reexports::wayland_server::Dispatch<
            ZwpPrimarySelectionSourceV1,
            PrimarySourceUserData,
            Self,
        >>::destroyed(state, client, resource, data);
        if state.primary_selection_source.as_ref() == Some(&resource.id()) {
            state.primary_selection_source = None;
            clear_primary_selection(&state.display, &state.seat);
        }
    }
}
delegate_output!(Compositor);

/// An action for the log, with typed and noticed text reduced to its length.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "every other action carries no free text"
)]
fn redacted_action(action: &Action) -> String {
    match action {
        Action::Text { text } => format!("Text({} bytes)", text.as_str().len()),
        Action::Notice { text } => format!("Notice({} bytes)", text.as_str().len()),
        Action::Sequence { steps } => format!("Sequence({} steps)", steps.len()),
        other => format!("{other:?}"),
    }
}

fn log_speech_route(text: &tehuti_protocol::Text, first: Option<&Action>, plugin: bool) {
    match first {
        Some(Action::Notice { text: notice }) if notice.as_str() == "NO SPEECH MAPPING" => {
            tracing::info!(bytes = text.as_str().len(), "speech has no mapping");
        }
        Some(action) => {
            let shown = redacted_action(action);
            tracing::info!(bytes = text.as_str().len(), action = shown, "speech mapped");
        }
        None if plugin => tracing::info!(bytes = text.as_str().len(), "speech routed to a plugin"),
        None => tracing::info!(bytes = text.as_str().len(), "speech produced no action"),
    }
}

/// A score in thousandths as a decimal fraction, such as `0.875`.
fn thousandths(score: u16) -> String {
    format!(
        "{}.{:03}",
        score.checked_div(1000).unwrap_or_default(),
        score.checked_rem(1000).unwrap_or_default()
    )
}

fn log_transcript(session: u64, text: &tehuti_protocol::Text, admitted: bool) {
    tracing::info!(session, bytes = text.as_str().len(), "speech transcript received");
    if !admitted {
        tracing::info!("speech transcript dropped for a stale session");
    }
}

fn send_work<T>(
    slot: &mut Option<T>,
    start: fn() -> std::io::Result<T>,
    send: impl FnOnce(&T) -> Result<(), String>,
) -> Result<(), String> {
    let worker = match slot {
        Some(worker) => worker,
        None => slot.insert(start().map_err(|error| error.to_string())?),
    };
    let result = send(worker);
    if result.is_err() {
        *slot = None;
    }
    result
}

impl Compositor {
    fn save_wallpaper(&mut self, index: usize) -> std::io::Result<()> {
        crate::wallpaper::save(index)?;
        let _rejection = self.dispatch(DispatchInput::WallpaperSaved(index));
        Ok(())
    }

    fn volume_failure(request: &crate::volume::Request) -> (DispatchInput, &'static str) {
        match request {
            crate::volume::Request::Read | crate::volume::Request::Set(_) => {
                (DispatchInput::Volume(None), "VOLUME UNAVAILABLE")
            }
            crate::volume::Request::SetMute(_) | crate::volume::Request::ToggleMute => {
                (DispatchInput::AudioMuted(None), "SOUND UNAVAILABLE")
            }
            crate::volume::Request::SetMicrophoneMute(_) | crate::volume::Request::ToggleMicrophoneMute => {
                (DispatchInput::MicrophoneMuted(None), "SOUND UNAVAILABLE")
            }
            crate::volume::Request::ListOutputs => (
                DispatchInput::AudioOutputs(Err("Sound unavailable".into())),
                "SOUND UNAVAILABLE",
            ),
            crate::volume::Request::SelectOutputId(_) | crate::volume::Request::SelectOutput(_) => (
                DispatchInput::AudioOutputSelected(Err("Sound unavailable".into())),
                "SOUND UNAVAILABLE",
            ),
        }
    }

    fn volume_request(&mut self, request: crate::volume::Request, responder: Option<crate::ctl::Responder>) {
        let (input, notice) = Self::volume_failure(&request);
        if let Err(error) = send_work(&mut self.volume, crate::volume::Backend::start, |worker| {
            worker.submit(request, responder)
        }) {
            tracing::warn!(%error, "audio worker unavailable");
            let _rejection = self.dispatch(input);
            self.show_notice(notice);
        }
    }

    fn poll_volume(&mut self) {
        let replies: Vec<_> = self
            .volume
            .as_ref()
            .map_or_else(Vec::new, |backend| backend.poll().collect());
        for reply in replies {
            match reply {
                crate::volume::Reply::Read(result) => {
                    if let Err(error) = &result {
                        tracing::warn!(%error, "volume read failed");
                        self.show_notice(&format!("VOLUME UNAVAILABLE: {error}"));
                    }
                    let _rejection = self.dispatch(DispatchInput::Volume(result.ok()));
                }
                crate::volume::Reply::Set(Err(error)) => {
                    tracing::warn!(%error, "volume write failed");
                    self.show_notice(&format!("VOLUME UNAVAILABLE: {error}"));
                }
                crate::volume::Reply::Set(Ok(())) => {}
                crate::volume::Reply::Mute(result) => {
                    if let Err(error) = &result {
                        tracing::warn!(%error, "audio mute failed");
                        self.show_notice(&format!("SOUND UNAVAILABLE: {error}"));
                    }
                    self.corner.sound.replace(result.as_ref().ok().copied());
                    let _rejection = self.dispatch(DispatchInput::AudioMuted(result.ok()));
                }
                crate::volume::Reply::MicrophoneMute(result) => {
                    if let Err(error) = &result {
                        tracing::warn!(%error, "microphone mute failed");
                        self.show_notice(&format!("SOUND UNAVAILABLE: {error}"));
                    }
                    self.corner.mic.replace(result.as_ref().ok().copied());
                    let _rejection = self.dispatch(DispatchInput::MicrophoneMuted(result.ok()));
                }
                crate::volume::Reply::Outputs(result) => {
                    let _rejection = self.dispatch(DispatchInput::AudioOutputs(result));
                }
                crate::volume::Reply::OutputSelected(result) => {
                    if let Err(error) = &result {
                        tracing::warn!(%error, "audio output switch failed");
                    }
                    let _rejection = self.dispatch(DispatchInput::AudioOutputSelected(result));
                }
            }
        }
    }

    fn brightness_request(
        &mut self,
        request: crate::brightness::Request,
        responder: Option<crate::ctl::Responder>,
    ) {
        if let Err(error) = send_work(
            &mut self.brightness,
            crate::brightness::Backend::start,
            |worker| match responder {
                Some(sender) => worker.control(request, self.brightness_connector.clone(), sender),
                None => worker.request_for_output(request, self.brightness_connector.clone()),
            },
        ) {
            tracing::warn!(%error, "brightness worker unavailable");
            let _rejection = self.dispatch(DispatchInput::Brightness(None));
            self.show_notice("BRIGHTNESS UNAVAILABLE");
        }
    }

    fn poll_brightness(&mut self) {
        let replies: Vec<_> = self
            .brightness
            .as_ref()
            .map_or_else(Vec::new, |backend| backend.poll().collect());
        for reply in replies {
            match reply {
                crate::brightness::Reply::Read(result) => {
                    if let Err(error) = &result {
                        tracing::warn!(%error, "brightness read failed");
                        self.show_brightness_error(error);
                    }
                    self.corner.brightness.replace(result.as_ref().ok().copied());
                    let _rejection = self.dispatch(DispatchInput::Brightness(result.ok()));
                }
                crate::brightness::Reply::Set(Err(error)) => {
                    tracing::warn!(%error, "brightness write failed");
                    self.show_brightness_error(&error);
                }
                crate::brightness::Reply::Set(Ok(())) => {}
            }
        }
        if let Some(backend) = &self.brightness {
            for value in backend.poll_written() {
                self.corner.brightness.replace(Some(value));
            }
        }
    }

    fn show_brightness_error(&mut self, error: &crate::brightness::Error) {
        let _rejection = self.dispatch(DispatchInput::Brightness(None));
        match error {
            crate::brightness::Error::NoDevice => self.show_notice("NO BACKLIGHT DEVICE"),
            crate::brightness::Error::MissingI2cModule => self.show_notice("DDC NEEDS I2C-DEV MODULE"),
            crate::brightness::Error::NoI2cGroupAccess => self.show_notice("DDC NEEDS I2C GROUP ACCESS"),
            crate::brightness::Error::MissingDdcutil => self.show_notice("DDC NEEDS DDCUTIL"),
            crate::brightness::Error::MonitorUnresponsive => self.show_notice("MONITOR DDC UNAVAILABLE"),
            crate::brightness::Error::Program(reason) => self.show_notice(reason),
            crate::brightness::Error::Failed(_) => self.show_notice("BRIGHTNESS UNAVAILABLE"),
        }
    }
}

fn button_label(name: tehuti_protocol::ButtonName) -> String {
    serde_json::to_value(name)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{name:?}"))
}

const ESCAPE_KEYCODE: u32 = 9;

/// The `app_id` a toplevel declared, if any.
fn toplevel_app_id(surface: &ToplevelSurface) -> Option<String> {
    smithay::wayland::compositor::with_states(surface.wl_surface(), |states| {
        states
            .data_map
            .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
            .and_then(|attributes| {
                attributes
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .app_id
                    .clone()
            })
    })
}

/// Whether the client asked to be maximized and has not asked to be restored.
///
/// Held in the surface's own data, so it dies with the window. A maximize
/// request is answered at the tile size until the client unmaximizes or enters
/// fullscreen.
#[derive(Debug, Default)]
struct MaximizeRequest(core::sync::atomic::AtomicBool);

fn maximize_requested(toplevel: &ToplevelSurface) -> bool {
    smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
        states
            .data_map
            .get::<MaximizeRequest>()
            .is_some_and(|request| request.0.load(core::sync::atomic::Ordering::Relaxed))
    })
}

fn set_maximize_request(toplevel: &ToplevelSurface, maximized: bool) {
    smithay::wayland::compositor::with_states(toplevel.wl_surface(), |states| {
        let _inserted = states
            .data_map
            .insert_if_missing_threadsafe(MaximizeRequest::default);
        if let Some(request) = states.data_map.get::<MaximizeRequest>() {
            request.0.store(maximized, core::sync::atomic::Ordering::Relaxed);
        }
    });
}

/// The only writer of the Maximized state clients hear.
fn write_maximized(pending: &mut smithay::wayland::shell::xdg::ToplevelState, maximized: bool) {
    let _changed = if maximized {
        pending.states.set(xdg_toplevel::State::Maximized)
    } else {
        pending.states.unset(xdg_toplevel::State::Maximized)
    };
}

#[derive(Clone, Copy, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per surface; docs/text-faults.md"
)]
struct SurfacesOnScreen {
    notice: bool,
    settings: bool,
    list: bool,
    choice: bool,
    command_overlay: bool,
    adjuster: bool,
    keyboard: bool,
}

impl SurfacesOnScreen {
    const fn shows(self, surface: crate::text_faults::Surface) -> bool {
        use crate::text_faults::Surface;
        match surface {
            Surface::Bar | Surface::Ticker => true,
            Surface::Notice => self.notice,
            Surface::Settings => self.settings,
            Surface::Launcher => !self.choice && self.list,
            Surface::Choice => self.choice,
            Surface::CommandOverlay => self.command_overlay,
            Surface::Adjuster => self.adjuster,
            Surface::Keyboard => self.keyboard,
        }
    }
}

#[cfg(test)]
#[path = "state_focus_tests.rs"]
mod focus_tests;

#[cfg(test)]
mod tests {
    use super::Compositor;
    use core::time::Duration;
    use smithay::reexports::wayland_server::Display;
    use tehuti_protocol::Event;

    #[derive(Clone, Default)]
    struct Capture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .map_err(|_| std::io::Error::other("poisoned"))?
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn info_logs_carry_the_transcript_length_not_the_text() {
        let capture = Capture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .with_writer({
                let capture = capture.clone();
                move || capture.clone()
            })
            .finish();
        let secret = tehuti_protocol::Text::new("zebra password hunter2".into()).unwrap();
        tracing::subscriber::with_default(subscriber, || {
            super::log_transcript(1, &secret, true);
            super::log_speech_route(&secret, None, false);
            super::log_speech_route(&secret, None, true);
            let action = tehuti_protocol::Action::Text { text: secret.clone() };
            super::log_speech_route(&secret, Some(&action), false);
        });
        let logged = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        assert!(!logged.contains("hunter2"), "{logged}");
        assert!(logged.contains("bytes=22"), "{logged}");
    }

    fn only(surface: crate::text_faults::Surface) -> super::SurfacesOnScreen {
        use crate::text_faults::Surface;
        super::SurfacesOnScreen {
            notice: surface == Surface::Notice,
            settings: surface == Surface::Settings,
            list: surface == Surface::Launcher,
            choice: surface == Surface::Choice,
            command_overlay: surface == Surface::CommandOverlay,
            adjuster: surface == Surface::Adjuster,
            keyboard: surface == Surface::Keyboard,
        }
    }

    fn listed(compositor: &Compositor) -> Vec<String> {
        compositor
            .text_faults_scene()
            .iter()
            .filter_map(|entry| entry["surface"].as_str().map(str::to_owned))
            .collect()
    }

    #[test]
    fn each_surface_on_screen_lists_its_faults_under_its_own_name() {
        use crate::text_faults::{Kind, Surface, begin, drawn, note, scene};
        for surface in Surface::ALL {
            crate::text_faults::forget_all();
            let _pass = begin(surface);
            note(surface, Kind::Missing, "x");
            drawn(Surface::Ticker, true);
            let shown = only(surface);
            for other in Surface::ALL {
                let expected = other == surface || matches!(other, Surface::Bar | Surface::Ticker);
                assert_eq!(shown.shows(other), expected, "{surface:?} opens {other:?}");
            }
            let entries = scene(|candidate| shown.shows(candidate));
            assert!(
                entries.contains(
                    &serde_json::json!({"surface": surface.name(), "text": "x", "fault": "missing"})
                ),
                "{surface:?}: {entries:?}"
            );
        }
    }

    #[test]
    fn a_compositor_opening_surfaces_puts_them_in_the_scene() {
        use tehuti_core::{
            choice::{Choice, Entry},
            choice_list::{Candidate, Slots},
        };
        type Open = fn(&mut Compositor);
        let opens: [(&str, Open); 4] = [
            ("choice", |compositor| {
                compositor.open_choice(Choice::yes_no("Approve?", Entry::new("Yes"), Entry::new("No")));
            }),
            ("launcher", |compositor| {
                compositor.open_choice_list(Slots {
                    title: "Choose".into(),
                    candidates: vec![Candidate {
                        name: "Example".into(),
                        meta: None,
                    }],
                    action: "Open".into(),
                    ..Slots::default()
                });
            }),
            ("keyboard", |compositor| {
                compositor.say(tehuti_protocol::Text::new("keyboard".into()).unwrap());
            }),
            ("command_overlay", |compositor| {
                compositor.say(tehuti_protocol::Text::new("what can I say".into()).unwrap());
            }),
        ];
        for (name, open) in opens {
            let display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = Compositor::new(&display.handle()).unwrap();
            crate::text_faults::forget_all();
            assert!(
                !listed(&compositor).iter().any(|listed| listed == name),
                "{name} closed"
            );
            open(&mut compositor);
            assert!(
                listed(&compositor).iter().any(|listed| listed == name),
                "{name} open"
            );
        }
    }

    fn open_adjuster(compositor: &mut Compositor) {
        let sysfs = tempfile::tempdir().unwrap();
        let backend = crate::brightness::Backend::with_sysfs_and_ddc(sysfs.path().to_path_buf(), |_| {
            Ok("VCP 10 C 128 255\n".into())
        })
        .unwrap();
        compositor.set_brightness_backend(backend);
        compositor.say(tehuti_protocol::Text::new("brightness".into()).unwrap());
        for _attempt in 0..400 {
            if compositor.adjuster().is_some() {
                return;
            }
            compositor.handle(&Event::Tick {
                elapsed: Duration::ZERO,
            });
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the adjuster did not open");
    }

    #[test]
    fn an_open_notice_settings_page_and_adjuster_report_their_faults() {
        use crate::text_faults::{Kind, Surface, begin, forget_all, note};
        type Open = fn(&mut Compositor);
        let opens: [(Surface, Open); 3] = [
            (Surface::Notice, |compositor| compositor.show_notice("Hello")),
            (Surface::Settings, |compositor| {
                compositor.say(tehuti_protocol::Text::new("open settings".into()).unwrap());
            }),
            (Surface::Adjuster, open_adjuster),
        ];
        for (surface, open) in opens {
            let display: Display<Compositor> = Display::new().unwrap();
            let mut compositor = Compositor::new(&display.handle()).unwrap();
            forget_all();
            let _pass = begin(surface);
            note(surface, Kind::Missing, "x");
            let fault = serde_json::json!({"surface": surface.name(), "text": "x", "fault": "missing"});
            assert!(
                !compositor.text_faults_scene().contains(&fault),
                "{surface:?} closed"
            );
            open(&mut compositor);
            assert!(
                compositor.text_faults_scene().contains(&fault),
                "{surface:?} open"
            );
        }
    }

    #[test]
    fn polling_speech_shows_the_process_outage_notice() {
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let directory = tempfile::tempdir().unwrap();
        compositor.set_speech(crate::speech::SpeechProcess::new(vec![
            directory.path().join("missing-speech").into_os_string(),
        ]));
        assert_eq!(compositor.visible_notice_text(), None);

        compositor.handle(&Event::Tick {
            elapsed: Duration::ZERO,
        });

        assert_eq!(compositor.visible_notice_text(), None);
        compositor.handle(&Event::Tick {
            elapsed: Duration::ZERO,
        });
        assert_eq!(compositor.visible_notice_text(), None);
        compositor.handle(&Event::Tick {
            elapsed: Duration::from_secs(1),
        });
        assert_eq!(
            compositor.visible_notice_text().as_deref(),
            Some("Speech program not found")
        );
        assert!(compositor.speech_notice_visible());
    }

    fn compositor() -> (Display<Compositor>, Compositor) {
        let display: Display<Compositor> = Display::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_driver_input(false);
        (display, compositor)
    }

    fn is_down(compositor: &Compositor, code: u32) -> bool {
        compositor
            .keyboard
            .pressed_keys()
            .contains(&smithay::input::keyboard::Keycode::new(code))
    }

    #[test]
    fn tapped_key_is_held_until_the_hold_time_passes() {
        let (_display, mut compositor) = compositor();
        compositor.tap_held(smithay::input::keyboard::Keycode::new(9), &[]);
        assert!(is_down(&compositor, 9));
        assert!(compositor.take_release_request().is_some());

        compositor.advance_clocks(Duration::from_millis(39));
        compositor.release_due_keys();
        assert!(is_down(&compositor, 9));

        compositor.advance_clocks(Duration::from_millis(1));
        compositor.release_due_keys();
        assert!(!is_down(&compositor, 9));
        assert_eq!(compositor.release_timer_fired(), None);
    }

    #[test]
    fn the_focused_context_sets_how_long_a_tap_is_held() {
        let (_display, mut compositor) = compositor();
        let context =
            tehuti_protocol::parse_context("app_id = 'org.example.Game'\nkey_hold_ms = 120\nbuttons = {}\n")
                .unwrap();
        compositor.set_contexts(vec![context]);
        compositor.speech_context = Some("org.example.Game".to_owned());
        compositor.tap_held(smithay::input::keyboard::Keycode::new(9), &[]);

        compositor.advance_clocks(Duration::from_millis(119));
        compositor.release_due_keys();
        assert!(is_down(&compositor, 9));

        compositor.advance_clocks(Duration::from_millis(1));
        compositor.release_due_keys();
        assert!(!is_down(&compositor, 9));
    }

    fn hold_ms_after_tap(compositor: &mut Compositor, focus: &str) -> u64 {
        compositor.speech_context = Some(focus.to_owned());
        u64::try_from(compositor.key_hold().as_millis()).unwrap()
    }

    fn context(source: &str) -> tehuti_protocol::Context {
        tehuti_protocol::parse_context(source).unwrap()
    }

    #[test]
    fn key_hold_falls_back_from_own_context_to_global_to_default() {
        let (_display, mut compositor) = compositor();
        compositor.set_contexts(vec![
            context("app_id = '*'\nkey_hold_ms = 80\nbuttons = {}\n"),
            context("app_id = 'org.example.Slow'\nkey_hold_ms = 120\nbuttons = {}\n"),
            context("app_id = 'org.example.Plain'\nbuttons = {}\n"),
        ]);
        assert_eq!(hold_ms_after_tap(&mut compositor, "org.example.Plain"), 80);
        assert_eq!(hold_ms_after_tap(&mut compositor, "org.example.Slow"), 120);
        assert_eq!(hold_ms_after_tap(&mut compositor, "org.example.Plain"), 80);
        compositor.set_contexts(vec![context("app_id = 'org.example.Plain'\nbuttons = {}\n")]);
        assert_eq!(hold_ms_after_tap(&mut compositor, "org.example.Plain"), 40);
    }

    #[test]
    fn hold_changes_when_focus_moves_to_a_context_without_one() {
        let (_display, mut compositor) = compositor();
        compositor.set_contexts(vec![
            context("app_id = 'org.example.Slow'\nkey_hold_ms = 120\nbuttons = {}\n"),
            context("app_id = 'org.example.Plain'\nbuttons = {}\n"),
        ]);
        let key = smithay::input::keyboard::Keycode::new(9);
        compositor.speech_context = Some("org.example.Slow".to_owned());
        compositor.tap_held(key, &[]);
        compositor.advance_clocks(Duration::from_millis(120));
        compositor.release_due_keys();
        compositor.speech_context = Some("org.example.Plain".to_owned());
        compositor.tap_held(key, &[]);
        compositor.advance_clocks(Duration::from_millis(39));
        compositor.release_due_keys();
        assert!(is_down(&compositor, 9));
        compositor.advance_clocks(Duration::from_millis(1));
        compositor.release_due_keys();
        assert!(!is_down(&compositor, 9));
    }

    #[test]
    fn double_tap_is_not_released_by_the_first_hold() {
        let (_display, mut compositor) = compositor();
        let key = smithay::input::keyboard::Keycode::new(9);
        compositor.tap_held(key, &[]);
        compositor.advance_clocks(Duration::from_millis(30));
        compositor.tap_held(key, &[]);
        compositor.advance_clocks(Duration::from_millis(30));
        compositor.release_due_keys();
        assert!(is_down(&compositor, 9));
        compositor.advance_clocks(Duration::from_millis(39));
        compositor.release_due_keys();
        assert!(is_down(&compositor, 9));
        compositor.advance_clocks(Duration::from_millis(1));
        compositor.release_due_keys();
        assert!(!is_down(&compositor, 9));
    }

    #[test]
    fn shared_modifier_stays_down_for_the_later_chord() {
        let (_display, mut compositor) = compositor();
        let control = smithay::input::keyboard::Keycode::new(37);
        compositor.tap_held(smithay::input::keyboard::Keycode::new(38), &[control]);
        compositor.advance_clocks(Duration::from_millis(30));
        compositor.tap_held(smithay::input::keyboard::Keycode::new(39), &[control]);
        compositor.advance_clocks(Duration::from_millis(10));
        compositor.release_due_keys();
        assert!(!is_down(&compositor, 38));
        assert!(is_down(&compositor, 39));
        assert!(is_down(&compositor, 37));
        compositor.advance_clocks(Duration::from_millis(30));
        compositor.release_due_keys();
        assert!(!is_down(&compositor, 39));
        assert!(!is_down(&compositor, 37));
    }

    #[test]
    fn focus_change_releases_held_keys() {
        let (_display, mut compositor) = compositor();
        compositor.tap_held(smithay::input::keyboard::Keycode::new(9), &[]);
        compositor.taps.focus_changed();
        compositor.focus_change_dispatch = Some(super::DispatchInput::TextField {
            active: false,
            changed: false,
            kind: tehuti_core::keyboard::FieldKind::Normal,
        });
        compositor.flush_focus_change();
        assert!(!is_down(&compositor, 9));
    }

    #[test]
    fn pending_focus_flush_keeps_a_modifier_pushed_after_the_change() {
        let (_display, mut compositor) = compositor();
        compositor.taps.focus_changed();
        compositor.focus_change_dispatch = Some(super::DispatchInput::TextField {
            active: false,
            changed: false,
            kind: tehuti_core::keyboard::FieldKind::Normal,
        });
        let control = smithay::input::keyboard::Keycode::new(37);
        compositor.tap_held(smithay::input::keyboard::Keycode::new(38), &[control]);
        assert!(is_down(&compositor, 37));
        assert!(is_down(&compositor, 38));
    }

    #[test]
    fn retap_leaves_a_gap_before_the_next_press() {
        let (_display, mut compositor) = compositor();
        let key = smithay::input::keyboard::Keycode::new(9);
        compositor.tap_held(key, &[]);
        compositor.advance_clocks(Duration::from_millis(5));
        compositor.tap_held(key, &[]);
        assert!(!is_down(&compositor, 9));
        compositor.advance_clocks(tehuti_core::tap_hold::RETAP_GAP);
        compositor.release_due_keys();
        assert!(is_down(&compositor, 9));
    }

    #[test]
    fn failed_timer_releases_at_once_and_stays_idle() {
        let (_display, mut compositor) = compositor();
        compositor.tap_held(smithay::input::keyboard::Keycode::new(9), &[]);
        assert!(compositor.take_release_request().is_some());
        compositor.release_timer_failed();
        assert!(!is_down(&compositor, 9));
        compositor.tap_held(smithay::input::keyboard::Keycode::new(9), &[]);
        assert!(compositor.take_release_request().is_some());
    }

    #[test]
    fn full_sequence_queue_shows_notice_and_preserves_queued_steps() {
        use tehuti_protocol::{Action, KeyName, MAX_SEQUENCE_STEPS, SequenceStep};
        let (_display, mut compositor) = compositor();
        compositor.apply(&Action::Sequence {
            steps: vec![SequenceStep::Key {
                key: KeyName::B,
                mods: vec![],
            }]
            .try_into()
            .unwrap(),
        });
        compositor.apply(&Action::Sequence {
            steps: vec![
                SequenceStep::Key {
                    key: KeyName::N,
                    mods: vec![]
                };
                MAX_SEQUENCE_STEPS
            ]
            .try_into()
            .unwrap(),
        });
        assert_eq!(compositor.visible_notice_text(), None);
        compositor.apply(&Action::Sequence {
            steps: vec![SequenceStep::Key {
                key: KeyName::D,
                mods: vec![],
            }]
            .try_into()
            .unwrap(),
        });
        assert_eq!(
            compositor.visible_notice_text().as_deref(),
            Some("KEY SEQUENCE QUEUE FULL")
        );
        let follow = compositor.resolve_keysym("n").unwrap().raw();
        let dropped = compositor.resolve_keysym("d").unwrap().raw();
        for _ in 0..MAX_SEQUENCE_STEPS {
            compositor.advance_clocks(Duration::from_millis(40));
            assert!(compositor.release_timer_fired().is_some());
            assert!(is_down(&compositor, follow));
            assert!(!is_down(&compositor, dropped));
        }
        compositor.advance_clocks(Duration::from_millis(40));
        assert_eq!(compositor.release_timer_fired(), None);
        assert!(!is_down(&compositor, dropped));
    }

    #[test]
    fn sequence_releases_prefix_modifiers_before_pressing_the_follow_up_key() {
        use tehuti_protocol::{Action, KeyName, Modifier, SequenceStep};
        let (_display, mut compositor) = compositor();
        let ctrl = compositor.resolve_keysym("Control_L").unwrap().raw();
        let prefix = compositor.resolve_keysym("b").unwrap().raw();
        let follow = compositor.resolve_keysym("n").unwrap().raw();
        compositor.apply(&Action::Sequence {
            steps: vec![
                SequenceStep::Key {
                    key: KeyName::B,
                    mods: vec![Modifier::Ctrl],
                },
                SequenceStep::Key {
                    key: KeyName::N,
                    mods: vec![],
                },
            ]
            .try_into()
            .unwrap(),
        });
        assert!(is_down(&compositor, ctrl));
        assert!(is_down(&compositor, prefix));
        assert!(!is_down(&compositor, follow));
        assert!(compositor.take_release_request().is_some());

        compositor.advance_clocks(Duration::from_millis(40));
        assert!(compositor.release_timer_fired().is_some());
        assert!(
            !is_down(&compositor, ctrl),
            "prefix modifier releases before follow-up"
        );
        assert!(!is_down(&compositor, prefix));
        assert!(is_down(&compositor, follow));

        compositor.advance_clocks(Duration::from_millis(40));
        assert_eq!(compositor.release_timer_fired(), None);
        assert!(!is_down(&compositor, follow));
    }

    #[test]
    fn focus_change_cancels_remaining_steps_of_an_in_flight_sequence() {
        use tehuti_protocol::{Action, KeyName, Modifier, SequenceStep};
        let (_display, mut compositor) = compositor();
        let ctrl = compositor.resolve_keysym("Control_L").unwrap().raw();
        let prefix = compositor.resolve_keysym("b").unwrap().raw();
        let detach = compositor.resolve_keysym("d").unwrap().raw();
        compositor.apply(&Action::Sequence {
            steps: vec![
                SequenceStep::Key {
                    key: KeyName::B,
                    mods: vec![Modifier::Ctrl],
                },
                SequenceStep::Key {
                    key: KeyName::D,
                    mods: vec![],
                },
            ]
            .try_into()
            .unwrap(),
        });
        assert!(is_down(&compositor, ctrl));
        assert!(is_down(&compositor, prefix));

        let seat = compositor.seat.clone();
        smithay::input::SeatHandler::focus_changed(&mut compositor, &seat, None);
        compositor.flush_focus_change();
        compositor.advance_clocks(Duration::from_millis(40));
        compositor.release_due_keys();

        assert!(!is_down(&compositor, ctrl));
        assert!(!is_down(&compositor, prefix));
        assert!(
            !is_down(&compositor, detach),
            "cancelled step must not leak to new focus"
        );
    }
}
