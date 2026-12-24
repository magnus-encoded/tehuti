//! Release update badge, voice requests, and controller confirmation state.

use crate::pad::{PadFamily, Role};
use tehuti_protocol::{ButtonName, ButtonState};

/// Voice phrase that asks to apply an available update.
pub const UPDATE_PHRASE: &str = crate::phrases::UPDATE.primary;

/// Voice phrase that asks to roll back to the previous release.
pub const PREVIOUS_VERSION_PHRASE: &str = crate::phrases::PREVIOUS.primary;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Channel {
    #[default]
    Latest,
    Prerelease,
}

impl Channel {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Latest => "latest",
            Self::Prerelease => "prerelease",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "latest" => Some(Self::Latest),
            "prerelease" => Some(Self::Prerelease),
            _ => None,
        }
    }
}

/// Spoken update or rollback unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phrase {
    Update,
    PreviousVersion,
}

/// Recognizes the update or rollback phrase in `text`.
#[must_use]
pub fn parse_phrase(text: &str) -> Option<Phrase> {
    let normalized = tehuti_protocol::normalize_phrase(text);
    if crate::phrases::UPDATE.matches(&normalized) {
        return Some(Phrase::Update);
    }
    crate::phrases::PREVIOUS
        .matches(&normalized)
        .then_some(Phrase::PreviousVersion)
}

/// Whether a phrase is reserved even when a context maps it.
#[must_use]
pub fn is_reserved_phrase(text: &str) -> bool {
    parse_phrase(text) == Some(Phrase::PreviousVersion)
}

/// Installed, fallback and newer release versions reported by the compositor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseInfo {
    /// Currently installed release tag, when known.
    pub installed: Option<String>,
    /// Previous release tag (`tehuti.prev`) available for rollback, when present.
    pub previous: Option<String>,
    /// Newer release tag available to install, when newer than installed and not skipped.
    pub available: Option<String>,
}

/// An update or rollback awaiting a fresh controller confirmation press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingConfirmation {
    /// Apply the available update to `version`.
    Update { version: String },
    /// Roll back to `version`.
    Rollback {
        version: String,
        /// True when offered automatically after repeated failed starts.
        after_failed_starts: bool,
    },
}

/// Outcome of requesting an update or rollback prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestOutcome {
    /// Confirmation prompt is now open.
    Prompted,
    /// No update or previous version is available.
    Unavailable,
    /// An update or rollback script is already running.
    AlreadyRunning,
}

/// Result of a button press while [`PendingConfirmation`] owns the pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmationAction {
    /// Button consumed with no script started.
    Consumed,
    /// Prompt cancelled by Back.
    Cancelled,
    /// Fresh Confirm pressed for an update.
    ApplyUpdate,
    /// Fresh Confirm pressed for a rollback.
    ApplyRollback,
}

/// Result reported by the compositor after `tehuti-update` finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Update succeeded; `installed` and `previous` reflect the new on-disk tags.
    Updated {
        installed: Option<String>,
        previous: Option<String>,
    },
    /// Rollback succeeded; `installed` and `previous` reflect the swapped tags.
    RolledBack {
        installed: Option<String>,
        previous: Option<String>,
    },
    /// The script exited with an error or could not be started.
    Failed(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum RunningVersion {
    #[default]
    Unread,
    Read(Option<String>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateState {
    info: ReleaseInfo,
    running_version: RunningVersion,
    confirmation: Option<PendingConfirmation>,
    running: bool,
    confirm_held: bool,
    held_buttons: Vec<ButtonName>,
}

impl UpdateState {
    /// Currently known release tags.
    #[must_use]
    pub const fn info(&self) -> &ReleaseInfo {
        &self.info
    }

    /// Newer release tag to offer on the bar, or `None` while an update is running.
    #[must_use]
    pub fn available(&self) -> Option<&str> {
        (!self.running)
            .then_some(self.info.available.as_deref())
            .flatten()
    }

    /// Previous release tag available for rollback.
    #[must_use]
    pub fn previous(&self) -> Option<&str> {
        self.info.previous.as_deref()
    }

    #[must_use]
    pub fn running_version(&self) -> Option<&str> {
        match &self.running_version {
            RunningVersion::Read(version) => version.as_deref(),
            RunningVersion::Unread => None,
        }
    }

    #[must_use]
    pub const fn has_read_running_version(&self) -> bool {
        !matches!(self.running_version, RunningVersion::Unread)
    }

    #[must_use]
    pub fn restart_ready(&self) -> bool {
        !self.running
            && self.info.installed.is_some()
            && matches!(&self.running_version, RunningVersion::Read(running) if *running != self.info.installed)
    }

    /// The pending confirmation prompt, if one is open.
    #[must_use]
    pub const fn confirmation(&self) -> Option<&PendingConfirmation> {
        self.confirmation.as_ref()
    }

    /// True while an update or rollback script is executing.
    #[must_use]
    pub const fn running(&self) -> bool {
        self.running
    }

    /// Replaces release metadata from a local read or background check.
    pub fn set_info(&mut self, info: ReleaseInfo) {
        self.info = info;
        if self.running_version == RunningVersion::Unread {
            self.running_version = RunningVersion::Read(self.info.installed.clone());
        }
        if self.info.available.is_none()
            && matches!(self.confirmation, Some(PendingConfirmation::Update { .. }))
        {
            self.confirmation = None;
        }
        if self.info.previous.is_none()
            && matches!(self.confirmation, Some(PendingConfirmation::Rollback { .. }))
        {
            self.confirmation = None;
        }
    }

    /// Offers a rollback confirmation after repeated failed starts, when a fallback exists.
    pub fn offer_failed_start_rollback(&mut self) {
        if self.running {
            return;
        }
        if let Some(version) = self.info.previous.clone() {
            self.confirm_held = false;
            self.confirmation = Some(PendingConfirmation::Rollback {
                version,
                after_failed_starts: true,
            });
        }
    }

    /// Opens the update confirmation prompt when a newer release exists.
    pub fn request_update(&mut self, confirm_held: bool) -> RequestOutcome {
        if self.running {
            return RequestOutcome::AlreadyRunning;
        }
        if let Some(version) = self.info.available.clone() {
            self.confirm_held = confirm_held;
            self.confirmation = Some(PendingConfirmation::Update { version });
            RequestOutcome::Prompted
        } else {
            RequestOutcome::Unavailable
        }
    }

    /// Opens the rollback confirmation prompt when a previous version exists.
    pub fn request_rollback(&mut self, confirm_held: bool) -> RequestOutcome {
        if self.running {
            return RequestOutcome::AlreadyRunning;
        }
        if let Some(version) = self.info.previous.clone() {
            self.confirm_held = confirm_held;
            self.confirmation = Some(PendingConfirmation::Rollback {
                version,
                after_failed_starts: false,
            });
            RequestOutcome::Prompted
        } else {
            RequestOutcome::Unavailable
        }
    }

    /// Marks an update or rollback as started directly from Settings after inline confirmation.
    pub fn start_running(&mut self) -> bool {
        if self.running {
            return false;
        }
        self.running = true;
        self.confirmation = None;
        true
    }

    pub fn cancel(&mut self) {
        self.confirmation = None;
        self.confirm_held = false;
    }

    /// Handles a controller disconnect without discarding an automatic recovery prompt.
    pub fn controller_disconnected(&mut self) {
        self.confirm_held = false;
        self.held_buttons.clear();
        if !matches!(
            self.confirmation,
            Some(PendingConfirmation::Rollback {
                after_failed_starts: true,
                ..
            })
        ) {
            self.confirmation = None;
        }
    }

    /// Records completion of an update or rollback script.
    pub fn finish(&mut self, outcome: Outcome) {
        self.running = false;
        self.confirmation = None;
        self.confirm_held = false;
        match outcome {
            Outcome::Updated { installed, previous } | Outcome::RolledBack { installed, previous } => {
                self.info.available = None;
                if installed.is_some() {
                    self.info.installed = installed;
                }
                if previous.is_some() {
                    self.info.previous = previous;
                }
            }
            Outcome::Failed(_) => {}
        }
    }

    pub fn consume_held_release(&mut self, name: ButtonName, state: ButtonState) -> bool {
        if self.confirmation.is_none() && self.held_buttons.contains(&name) {
            if state == ButtonState::Released {
                self.held_buttons.retain(|held| *held != name);
            }
            return true;
        }
        false
    }

    fn track_button(&mut self, name: ButtonName, state: ButtonState) {
        match state {
            ButtonState::Pressed if !self.held_buttons.contains(&name) => {
                self.held_buttons.push(name);
            }
            ButtonState::Released => self.held_buttons.retain(|held| *held != name),
            ButtonState::Pressed => {}
        }
    }

    fn fresh_confirm(&mut self, family: PadFamily, name: ButtonName, state: ButtonState) -> bool {
        if name == family.button(Role::Confirm) {
            let was_held = core::mem::replace(&mut self.confirm_held, state == ButtonState::Pressed);
            return !was_held && state == ButtonState::Pressed;
        }
        state == ButtonState::Pressed
    }

    /// Handles a pad button while [`PendingConfirmation`] is open.
    pub fn confirmation_button(
        &mut self,
        family: PadFamily,
        name: ButtonName,
        state: ButtonState,
    ) -> ConfirmationAction {
        if self.confirmation.is_none() {
            return ConfirmationAction::Consumed;
        }
        self.track_button(name, state);
        if !self.fresh_confirm(family, name, state) {
            return ConfirmationAction::Consumed;
        }
        if name == family.button(Role::Back) {
            self.cancel();
            return ConfirmationAction::Cancelled;
        }
        if name == family.button(Role::Confirm) {
            let pending = self.confirmation.take();
            self.running = true;
            return match pending {
                Some(PendingConfirmation::Update { .. }) => ConfirmationAction::ApplyUpdate,
                Some(PendingConfirmation::Rollback { .. }) => ConfirmationAction::ApplyRollback,
                None => ConfirmationAction::Consumed,
            };
        }
        ConfirmationAction::Consumed
    }

    /// Overlay text for the active confirmation prompt, using the connected pad's labels.
    #[must_use]
    pub fn confirmation_text(&self, family: PadFamily) -> Option<String> {
        let confirm = family.label(family.button(Role::Confirm));
        let back = family.label(family.button(Role::Back));
        match self.confirmation.as_ref()? {
            PendingConfirmation::Update { version } => Some(format!(
                "UPDATE TO {}?\n{confirm} CONFIRM / {back} CANCEL",
                version.to_ascii_uppercase()
            )),
            PendingConfirmation::Rollback {
                version,
                after_failed_starts: false,
            } => Some(format!(
                "PREVIOUS VERSION {}?\n{confirm} CONFIRM / {back} CANCEL",
                version.to_ascii_uppercase()
            )),
            PendingConfirmation::Rollback {
                version,
                after_failed_starts: true,
            } => Some(format!(
                "REPEATED FAILED STARTS\nPREVIOUS VERSION {}?\n{confirm} CONFIRM / {back} CANCEL",
                version.to_ascii_uppercase()
            )),
        }
    }
}
