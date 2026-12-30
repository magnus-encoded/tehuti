//! Session control uses explicit actions, never input routing.
use super::Compositor;
use crate::ctl::{Audio, Command, Record, Reply, Response, Settings, Update, Volume, Wallpaper};
use serde_json::{Value, json};
use std::path::Path;
use tehuti_core::dispatch::Effect;

impl Compositor {
    pub fn set_headless_output(&mut self, node: std::path::PathBuf, hardware_input: bool) {
        self.headless = Some((node, hardware_input));
    }

    pub const fn set_hardware_input(&mut self, active: bool) {
        if let Some((_, hardware_input)) = &mut self.headless {
            *hardware_input = active;
        }
    }

    #[must_use]
    pub fn headless_output(&self) -> Option<(&Path, bool)> {
        self.headless
            .as_ref()
            .map(|(node, active)| (node.as_path(), *active))
    }

    /// # Errors
    /// Validates destinations and reports failures without changing approval state.
    #[expect(clippy::too_many_lines, reason = "exhaustive typed control dispatch")]
    pub fn control(&mut self, command: Command, directory: &Path) -> Result<Response, String> {
        let ready = |value| Ok(Response::Ready(value));
        if command.changes_controls() && self.prompt_open() {
            return Err("a menu or approval is open".into());
        }
        match command {
            Command::Update { action } => return self.control_update(action),
            Command::Audio { action } => return self.control_audio(action),
            Command::Wallpaper { action } => return ready(self.control_wallpaper(&action)?),
            Command::Volume { action } => {
                let effect = match action {
                    Volume::Read => Effect::ReadVolume,
                    Volume::Set(value) => Effect::SetVolume(value.into()),
                    Volume::Mute => Effect::SetMute(true),
                    Volume::Unmute => Effect::SetMute(false),
                    Volume::Toggle => Effect::ToggleMute,
                };
                return Ok(self.control_device(effect));
            }
            Command::Brightness { percent } => {
                let effect = percent.map_or(Effect::ReadBrightness, |value| {
                    Effect::SetBrightness(tehuti_core::adjuster::clamp_brightness(value.into()))
                });
                return Ok(self.control_device(effect));
            }
            Command::Record { action } => return ready(json!(self.control_record(action)?)),
            Command::Settings { action } => {
                for effect in self.dispatch.set_settings_open(matches!(action, Settings::Open)) {
                    let _reply = self.run_effect(effect);
                }
                return ready(json!(Reply::Settings {
                    open: self.settings().open
                }));
            }
            Command::Status => {
                let focused = self.focused_identity();
                let mut status = json!({"pid": std::process::id(), "version": env!("CARGO_PKG_VERSION"), "id": focused, "focused": focused.is_some(), "app_id": self.focused_window_label().0, "restart_requested": self.restart_requested()});
                if let (Some((node, active)), Some(fields)) = (self.headless_output(), status.as_object_mut())
                {
                    fields.extend([
                        ("output".to_owned(), json!("headless")),
                        ("render_node".to_owned(), json!(node)),
                        ("hardware_input".to_owned(), json!(active)),
                    ]);
                }
                return ready(status);
            }
            Command::Windows => return ready(self.control_windows()),
            Command::Workspaces => return ready(self.control_workspaces()),
            Command::Outputs => return ready(self.control_outputs()),
            Command::Events | Command::EventsSnapshot => {
                return ready(json!(self.control_events()));
            }
            Command::Layout { action } => self.apply_layout(action),
            Command::Focus { identity } => {
                self.placement
                    .focus_destination(identity)
                    .map_err(|error| error.to_string())?;
                let ended_desktop = self.end_desktop_view();
                self.place_layout();
                if ended_desktop {
                    self.move_pointer();
                }
            }
            Command::Close { identity } => {
                let identity = identity
                    .or_else(|| self.focused_identity())
                    .ok_or("no focused window")?;
                let key = self
                    .placement
                    .placed(|_| 0.0)
                    .into_iter()
                    .find(|placed| placed.identity == identity)
                    .map(|placed| placed.key.clone())
                    .ok_or("unknown window id")?;
                self.request_close(&key);
            }
            Command::Notice { text } => {
                let text = tehuti_protocol::Text::new(text)?;
                self.show_notice(text.as_str());
            }
            Command::Launch { app } => {
                let installed = self.launcher.installed();
                let entry = tehuti_core::AppIdentity::new(&app)
                    .find_in(&installed)
                    .map(str::to_owned)
                    .or_else(|| {
                        self.launcher
                            .table()
                            .entries()
                            .iter()
                            .filter(|destination| {
                                destination.source == crate::destinations::Source::Desktop
                                    && destination.name.eq_ignore_ascii_case(&app)
                            })
                            .flat_map(|destination| &destination.routes)
                            .flat_map(|route| &route.steps)
                            .find_map(|step| match &step.target {
                                crate::destinations::Target::Desktop(entry) => Some(entry.clone()),
                                crate::destinations::Target::Url(_)
                                | crate::destinations::Target::Action(_)
                                | crate::destinations::Target::Window(_)
                                | crate::destinations::Target::Application(_)
                                | crate::destinations::Target::Menu(_)
                                | crate::destinations::Target::Workspace(_)
                                | crate::destinations::Target::Aspect(_) => None,
                            })
                    })
                    .ok_or("unknown desktop application; raw commands require --command")?;
                self.launcher.control_launch(&crate::desktop::launch_for(
                    &entry,
                    self.launch_socket.as_deref().ok_or("no compositor socket")?,
                )?)?;
            }
            Command::LaunchCommand { program, arguments } => {
                if program.is_empty()
                    || program.contains('\0')
                    || arguments.iter().any(|arg| arg.contains('\0'))
                {
                    return Err("invalid command".into());
                }
                let mut launch = crate::launch::Launch::new(&program, "ctl command")
                    .on_socket(self.launch_socket.as_deref().ok_or("no compositor socket")?);
                for argument in arguments {
                    launch = launch.arg(argument);
                }
                self.launcher.control_launch(&launch)?;
            }
            Command::DisplayScale { scale } => {
                if !(1..=8).contains(&scale)
                    || self
                        .output
                        .as_ref()
                        .and_then(smithay::output::Output::current_mode)
                        .is_none()
                {
                    return Err("scale requires an output and an integer from 1 to 8".into());
                }
                self.change_display_scale(core::num::NonZeroU32::new(scale).ok_or("invalid scale")?);
            }
            Command::DisplayMode { .. } => {
                return Err("display mode must be handled by the output backend".into());
            }
            Command::Shot { path } => {
                crate::driver_shot::save(self, &path).map_err(|_| "output capture failed".to_owned())?;
                return ready(json!({"path": path}));
            }
            Command::ShotWindow { path } => {
                if self.desktop_shown() {
                    return Err("no focused window".into());
                }
                let focused = self
                    .placement
                    .focused()
                    .and_then(|key| self.placement.window(key))
                    .ok_or("no focused window")?;
                let location = self
                    .space
                    .element_location(focused)
                    .ok_or("window is not mapped")?;
                let size = focused.layout_size();
                let scale = self
                    .output
                    .as_ref()
                    .ok_or("no active output")?
                    .current_scale()
                    .integer_scale();
                let mut frame =
                    crate::driver_shot::frame(self, "00:00").map_err(|_| "window capture failed")?;
                let left = u32::try_from(location.x.saturating_mul(scale).max(0))
                    .map_err(|_| "invalid window geometry")?;
                let top = u32::try_from(location.y.saturating_mul(scale).max(0))
                    .map_err(|_| "invalid window geometry")?;
                let width = u32::try_from(size.w.saturating_mul(scale))
                    .map_err(|_| "invalid window geometry")?
                    .min(frame.width().saturating_sub(left));
                let height = u32::try_from(size.h.saturating_mul(scale))
                    .map_err(|_| "invalid window geometry")?
                    .min(frame.height().saturating_sub(top));
                if width == 0 || height == 0 {
                    return Err("window is outside the output".into());
                }
                image::imageops::crop(&mut frame, left, top, width, height)
                    .to_image()
                    .save_with_format(&path, image::ImageFormat::Png)
                    .map_err(|_| "cannot save window capture")?;
                return ready(json!({"path": path}));
            }
            Command::ContextList => return ready(self.control_contexts()),
            Command::ContextActive => {
                let (app, title) = self.focused_window_label();
                let active = app.as_deref().and_then(|app| {
                    tehuti_core::own_context(self.contexts(), app, title.as_deref().unwrap_or_default())
                });
                return ready(
                    json!({"app_id": active.map(tehuti_protocol::Context::app_id), "global": self.contexts().iter().any(|context| context.app_id() == "*")}),
                );
            }
            Command::ContextReload => {
                let reload = crate::contexts::reload(directory)
                    .map_err(|_| "context directory unavailable".to_owned())?;
                let skipped = !reload.skipped.is_empty();
                self.apply_reload(Ok(reload));
                if skipped {
                    return Err("invalid context files; last good versions retained".into());
                }
                return ready(self.control_contexts());
            }
            Command::ContextCheck { path } => {
                let checked = crate::contexts::check(path.as_deref().unwrap_or(directory))
                    .map_err(|error| error.to_string())?;
                if !checked.skipped.is_empty() || !checked.phrase_warnings.is_empty() {
                    return Err("context check failed; repair invalid files or phrases".into());
                }
                return ready(json!({"valid": true, "count": checked.contexts.len()}));
            }
            Command::PluginList => {
                return ready(
                    self.plugins
                        .as_ref()
                        .map_or_else(|| json!([]), crate::plugins::Plugins::control_list),
                );
            }
            Command::PluginRestart { plugin } => {
                self.plugins
                    .as_mut()
                    .ok_or("unknown plugin")?
                    .request_restart(&plugin)?;
                return ready(json!({"id": plugin}));
            }
            Command::SessionRestart => self.apply(&tehuti_protocol::Action::Restart),
        }
        ready(json!({}))
    }

    fn prompt_open(&self) -> bool {
        self.dispatch.approval_pending() || self.secret_confirmation_text().is_some()
    }

    pub(super) fn update_status(&self) -> Reply {
        let update = self.update_state();
        Reply::Update {
            installed: update.info().installed.clone(),
            previous: update
                .previous()
                .filter(|tag| *tag != "unknown")
                .map(str::to_owned),
            available: update.available().map(str::to_owned),
            channel: self.settings().updates.channel.name(),
            running: update.running(),
        }
    }

    fn control_update(&mut self, action: Update) -> Result<Response, String> {
        use tehuti_core::update::Phrase;
        let phrase = match action {
            Update::Status => return Ok(Response::Ready(json!(self.update_status()))),
            Update::Check => {
                let manager = self.update_manager.as_mut().ok_or("update checks unavailable")?;
                let (sender, receiver) = std::sync::mpsc::channel();
                manager.control_check(sender)?;
                return Ok(Response::Pending(receiver));
            }
            Update::Apply => Phrase::Update,
            Update::Rollback => Phrase::PreviousVersion,
        };
        for effect in self.dispatch.open_update_confirmation(phrase)? {
            let _reply = self.run_effect(effect);
        }
        Ok(Response::Ready(json!({"open": true})))
    }

    fn control_device(&mut self, effect: Effect) -> Response {
        let (sender, receiver) = std::sync::mpsc::channel();
        self.carry_out(effect, Some(sender));
        Response::Pending(receiver)
    }

    fn control_audio(&mut self, action: Audio) -> Result<Response, String> {
        let (sender, receiver) = std::sync::mpsc::channel();
        super::send_work(&mut self.volume, crate::volume::Backend::start, |worker| {
            worker.control_audio(action, sender)
        })?;
        Ok(Response::Pending(receiver))
    }

    fn control_wallpaper(&mut self, action: &Wallpaper) -> Result<Value, String> {
        let settings = self.settings();
        let current = settings.wallpaper_current;
        let mut indices = 0..settings.wallpapers.len();
        let index = match action {
            Wallpaper::List => {
                let wallpapers: Vec<_> = indices
                    .map(|index| {
                        settings.wallpaper_name(index).map_or_else(
                            || json!({"locked": true}),
                            |name| json!({"name": name, "current": index == current, "locked": false}),
                        )
                    })
                    .collect();
                return Ok(json!({"wallpapers": wallpapers}));
            }
            Wallpaper::Set(name) => indices
                .find(|index| settings.wallpaper_name(*index) == Some(name.as_str()))
                .ok_or("unknown wallpaper")?,
            Wallpaper::Next => settings
                .next_wallpaper(current.saturating_add(1))
                .or_else(|| settings.next_wallpaper(0))
                .ok_or("no wallpaper available")?,
        };
        self.save_wallpaper(index).map_err(|_| "wallpaper save failed")?;
        crate::wallpaper::preview(index).map_err(|_| "wallpaper preview failed")?;
        Ok(json!({"name": self.settings().wallpaper_name(index)}))
    }

    fn control_record(&mut self, action: Record) -> Result<Reply, String> {
        use tehuti_core::menu::Command as Menu;
        match (action, self.recording_active()) {
            (Record::Start, true) => return Err("already recording".into()),
            (Record::Start | Record::Toggle, false) => {
                if self.recording.is_some() {
                    return Err("recording is still saving".into());
                }
                let _reply = self.run_effect(Effect::RunMenuCommand(Menu::StartRecording));
                if !self.recording_active() {
                    return Err(self
                        .recording_failure
                        .clone()
                        .unwrap_or_else(|| "recording unavailable".into()));
                }
            }
            (Record::Stop, _) | (Record::Toggle, true) => {
                let _reply = self.run_effect(Effect::RunMenuCommand(Menu::StopRecording));
            }
            (Record::Status, _) => {}
        }
        Ok(Reply::Recording {
            recording: self.recording_active(),
        })
    }

    pub(crate) fn observe_control_input(&mut self, input: &tehuti_core::dispatch::Input) {
        use tehuti_core::dispatch::Input;
        let pad = matches!(
            input,
            Input::Event {
                event: tehuti_protocol::Event::Button { .. },
                ..
            } | Input::Sticks(_)
        );
        if !pad {
            return;
        }
        let keyboard = self.on_screen_keyboard();
        if keyboard.is_open() {
            return;
        }
        if let Input::Event {
            event: tehuti_protocol::Event::Button { name, .. },
            ..
        } = input
            && keyboard.holds(*name)
        {
            return;
        }
        let sequence = self.next_control_sequence();
        let event = if let Input::Event {
            event: tehuti_protocol::Event::Button { name, state },
            ..
        } = input
        {
            crate::ctl::Event::Button {
                sequence,
                name: *name,
                state: *state,
            }
        } else if let Input::Sticks(sticks) = input {
            crate::ctl::Event::Sticks {
                sequence,
                left: sticks.left,
                right: sticks.right,
            }
        } else {
            return;
        };
        self.push_control_input(event);
    }

    pub(crate) fn observe_window_added(
        &mut self,
        identity: u64,
        app_id: Option<String>,
        title: Option<String>,
    ) {
        let sequence = self.next_control_sequence();
        self.push_control_input(crate::ctl::Event::WindowAdded {
            sequence,
            identity,
            app_id,
            title,
        });
    }

    pub(crate) fn observe_window_removed(
        &mut self,
        identity: u64,
        app_id: Option<String>,
        title: Option<String>,
    ) {
        let sequence = self.next_control_sequence();
        self.push_control_input(crate::ctl::Event::WindowRemoved {
            sequence,
            identity,
            app_id,
            title,
        });
    }

    pub(crate) fn observe_window_configured(&mut self, identity: u64, size: crate::ctl::Size) {
        let sequence = self.next_control_sequence();
        self.push_control_input(crate::ctl::Event::WindowConfigured {
            sequence,
            identity,
            size,
        });
    }

    pub(crate) fn observe_window_committed(&mut self, identity: u64, size: crate::ctl::Size) {
        let sequence = self.next_control_sequence();
        self.push_control_input(crate::ctl::Event::WindowCommitted {
            sequence,
            identity,
            size,
        });
    }

    const fn next_control_sequence(&mut self) -> u64 {
        self.control_sequence = self.control_sequence.saturating_add(1);
        self.control_sequence
    }

    fn push_control_input(&mut self, event: crate::ctl::Event) {
        if self.control_inputs.len() == 256 {
            let _oldest = self.control_inputs.pop_front();
        }
        self.control_inputs.push_back(event);
    }

    pub(crate) fn finish_control_keyboard(&mut self) {
        for summary in self.dispatch.take_keyboard_summaries() {
            self.correct_speech_take_by_osk(summary.character_edits, summary.word_edits);
            let sequence = self.next_control_sequence();
            let mut inputs = summary.inputs;
            for layer in ["letters", "capitals", "symbols"] {
                let _count = inputs.entry(layer.into()).or_default();
            }
            self.push_control_input(crate::ctl::Event::KeyboardSummary {
                sequence,
                inputs,
                character_edits: summary.character_edits,
                word_edits: summary.word_edits,
            });
        }
    }

    fn control_events(&self) -> Vec<crate::ctl::Event> {
        use crate::ctl::Event;
        let mut events = vec![Event::Focus {
            identity: self.focused_identity(),
            focused: self.focused_identity().is_some(),
        }];
        events.extend(self.placement.placed(|_| 0.0).iter().map(|window| Event::Window {
            identity: window.identity,
            focused: !self.desktop_shown() && window.focused,
        }));
        events.extend(self.contexts().iter().map(|context| Event::Context {
            app_id: context.app_id().to_owned(),
            title: context.title().map(str::to_owned),
        }));
        for output in &self.placement.snapshot().outputs {
            events.extend(
                output
                    .workspaces
                    .iter()
                    .enumerate()
                    .map(|(index, workspace)| Event::Workspace {
                        identity: workspace.workspace.0,
                        focused: index == output.active_workspace,
                    }),
            );
        }
        events.extend(self.space.outputs().filter_map(|output| {
            output.current_mode().map(|mode| Event::Mode {
                name: output.name(),
                width: mode.size.w,
                height: mode.size.h,
                refresh_mhz: mode.refresh,
                scale: output.current_scale().fractional_scale(),
            })
        }));
        if let Some(text) = self.visible_notice_text() {
            events.push(Event::Notice { text });
        }
        events.extend(self.control_inputs.iter().cloned());
        events
    }

    fn control_windows(&self) -> Value {
        let windows: Vec<_> = self
            .placement
            .placed(|_| 0.0)
            .into_iter()
            .map(|placed| {
                let app_id = placed.window.toplevel().and_then(|surface| {
                    smithay::wayland::compositor::with_states(surface.wl_surface(), |states| {
                        states
                            .data_map
                            .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
                            .and_then(|data| {
                                data.lock().ok().and_then(|attributes| attributes.app_id.clone())
                            })
                    })
                });
                let location = self.space.element_location(placed.window).unwrap_or_default();
                let size = placed.window.layout_size();
                json!({"id": placed.identity, "app_id": app_id, "focused": !self.desktop_shown() && placed.focused,
                "geometry": {"x": location.x, "y": location.y, "width": size.w, "height": size.h}})
            })
            .collect();
        json!(windows)
    }

    fn control_workspaces(&self) -> Value {
        let workspaces: Vec<_> = self.placement.snapshot().outputs.iter().flat_map(|output| output.workspaces.iter().enumerate().map(|(index, workspace)| {
            json!({"id": workspace.workspace.0, "name": workspace.name, "output": output.output.0, "focused": index == output.active_workspace,
                "windows": workspace.columns.iter().flat_map(|column| column.tiles.iter().map(|tile| tile.window.0)).chain(workspace.helpers.iter().map(|window| window.0)).collect::<Vec<_>>()})
        })).collect();
        json!(workspaces)
    }

    fn control_outputs(&self) -> Value {
        let outputs: Vec<_> = self.space.outputs().map(|output| {
            let current = output.current_mode().map(|mode| json!({"width": mode.size.w, "height": mode.size.h, "refresh_mhz": mode.refresh}));
            let modes: Vec<_> = output.modes().iter().map(|mode| json!({"width": mode.size.w, "height": mode.size.h, "refresh_mhz": mode.refresh})).collect();
            json!({"name": output.name(), "mode": current, "modes": modes, "scale": output.current_scale().fractional_scale()})
        }).collect();
        json!(outputs)
    }

    fn control_contexts(&self) -> Value {
        json!(
            self.contexts()
                .iter()
                .map(|context| json!({"app_id": context.app_id(), "title": context.title()}))
                .collect::<Vec<_>>()
        )
    }
}
