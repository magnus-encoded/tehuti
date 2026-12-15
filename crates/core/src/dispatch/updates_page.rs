use super::Effect;
use crate::update::{Channel, UpdateState};
use tehuti_protocol::{Action, ButtonName};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UpdatesRow {
    #[default]
    Channel,
    Install,
    Restart,
    PreviousVersion,
}

impl UpdatesRow {
    pub const ALL: [Self; 4] = [Self::Channel, Self::Install, Self::Restart, Self::PreviousVersion];

    fn index(self) -> usize {
        Self::ALL.iter().position(|row| *row == self).unwrap_or(0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdatesPage {
    pub row: UpdatesRow,
    pub channel: Channel,
    pub installed: Option<String>,
    pub available: Option<String>,
    pub previous: Option<String>,
    pub running: Option<String>,
    pub restart_ready: bool,
    pub pending: Option<UpdatesRow>,
    pub(super) install_requested: bool,
}

impl UpdatesPage {
    #[must_use]
    pub const fn marked(&self) -> bool {
        self.available.is_some()
    }

    pub(super) fn sync(&mut self, update: &UpdateState) {
        let info = update.info();
        self.installed.clone_from(&info.installed);
        self.available = update.available().map(str::to_owned);
        self.previous.clone_from(&info.previous);
        self.running = update.running_version().map(str::to_owned);
        self.restart_ready = update.restart_ready();
        if (self.pending == Some(UpdatesRow::Restart) && !self.restart_ready)
            || (self.pending == Some(UpdatesRow::PreviousVersion) && self.previous.is_none())
        {
            self.pending = None;
        }
    }

    pub(super) const fn focus(&mut self, row: UpdatesRow) {
        self.row = row;
        self.pending = None;
    }

    pub(super) fn button(
        &mut self,
        name: ButtonName,
        confirm: ButtonName,
        effects: &mut Vec<Effect>,
    ) -> bool {
        let index = self.row.index();
        if name == ButtonName::DpadUp {
            self.focus(
                UpdatesRow::ALL
                    .get(index.saturating_sub(1))
                    .copied()
                    .unwrap_or_default(),
            );
        } else if name == ButtonName::DpadDown {
            self.focus(
                UpdatesRow::ALL
                    .get(index.saturating_add(1))
                    .copied()
                    .unwrap_or(UpdatesRow::PreviousVersion),
            );
        } else if self.row == UpdatesRow::Channel
            && matches!(name, ButtonName::DpadLeft | ButtonName::DpadRight)
        {
            let channel = if name == ButtonName::DpadLeft {
                Channel::Latest
            } else {
                Channel::Prerelease
            };
            if channel != self.channel {
                self.channel = channel;
                effects.push(Effect::SetUpdateChannel(channel));
            }
        } else if name == confirm {
            return self.confirm(effects);
        }
        false
    }

    fn confirm(&mut self, effects: &mut Vec<Effect>) -> bool {
        match self.row {
            UpdatesRow::Install => self.install_requested = true,
            UpdatesRow::Restart if self.restart_ready => {
                if self.pending == Some(UpdatesRow::Restart) {
                    self.pending = None;
                    effects.push(Effect::Apply(Action::Restart));
                    return true;
                }
                self.pending = Some(UpdatesRow::Restart);
            }
            UpdatesRow::PreviousVersion if self.previous.is_some() => {
                if self.pending == Some(UpdatesRow::PreviousVersion) {
                    self.pending = None;
                    effects.push(Effect::ApplyRollback);
                    return true;
                }
                self.pending = Some(UpdatesRow::PreviousVersion);
            }
            UpdatesRow::Channel | UpdatesRow::Restart | UpdatesRow::PreviousVersion => {}
        }
        false
    }

    pub(super) const fn cancel_pending(&mut self) -> bool {
        self.pending.take().is_some()
    }
}
