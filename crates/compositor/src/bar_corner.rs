use super::{Compositor, DispatchInput, send_work};
use crate::{brightness, pacing::Interval, volume};
use core::time::Duration;
use std::{io, sync::mpsc, time::Instant};
use tehuti_core::bar_corner::{Corner, Item};

#[derive(Debug, Default)]
pub(super) struct Sample<T> {
    value: Option<T>,
    pending: Option<mpsc::Receiver<Option<T>>>,
    last: Option<Instant>,
}

impl<T> Sample<T> {
    fn poll(
        &mut self,
        enabled: bool,
        now: Instant,
        start: impl FnOnce(mpsc::Sender<Option<T>>) -> Result<(), String>,
    ) {
        if !enabled {
            self.reset();
            return;
        }
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok(value) => self.replace(value),
                Err(mpsc::TryRecvError::Disconnected) => self.replace(None),
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < Duration::from_secs(5))
        {
            return;
        }
        self.last = Some(now);
        let (sender, receiver) = mpsc::channel();
        match start(sender) {
            Ok(()) => self.pending = Some(receiver),
            Err(error) => {
                tracing::warn!(%error, "bar reading unavailable");
                self.value = None;
            }
        }
    }

    pub(super) fn replace(&mut self, value: Option<T>) {
        self.pending = None;
        self.value = value;
    }

    pub(super) const fn refresh(&mut self) {
        self.last = None;
    }

    pub(super) fn reset(&mut self) {
        self.replace(None);
        self.refresh();
    }
}

#[derive(Debug)]
pub(super) struct Readings {
    reload: Interval,
    invalid: bool,
    battery: Sample<u8>,
    pub(super) brightness: Sample<u8>,
    pub(super) sound: Sample<bool>,
    pub(super) mic: Sample<bool>,
}

impl Default for Readings {
    fn default() -> Self {
        Self {
            reload: Interval::new(Duration::from_millis(500)),
            invalid: false,
            battery: Sample::default(),
            brightness: Sample::default(),
            sound: Sample::default(),
            mic: Sample::default(),
        }
    }
}

impl Compositor {
    pub(super) fn reload_corner(&mut self) {
        let Some(store) = &self.input_choices else { return };
        match store.bar_corner() {
            Ok(corner) => {
                self.corner.invalid = false;
                if self.settings().bar_corner != corner {
                    self.apply_corner(corner);
                }
            }
            Err(error) => {
                if !self.corner.invalid {
                    tracing::warn!(%error, "keeping the current bar corner");
                    self.corner.invalid = true;
                }
            }
        }
    }

    pub(super) fn save_corner(&mut self, corner: Corner) {
        let saved = self
            .input_choices
            .as_ref()
            .ok_or_else(|| io::Error::other("bar corner store unavailable"))
            .and_then(|store| store.set_bar_corner(&corner));
        match saved {
            Ok(()) => self.apply_corner(corner),
            Err(error) => {
                tracing::warn!(%error, "bar corner was not saved");
                self.show_notice("BAR CORNER NOT SAVED");
            }
        }
    }

    fn apply_corner(&mut self, corner: Corner) {
        let _rejection = self.dispatch(DispatchInput::BarCorner(corner));
    }

    pub(super) fn poll_corner(&mut self) {
        let now = self.clock_now();
        if self.corner.reload.due(now) {
            self.reload_corner();
        }
        let items = self.dispatch.settings().bar_corner.items();
        self.corner
            .battery
            .poll(items.contains(&Item::Battery), now, |sender| {
                self.quick_info
                    .sample_battery(sender)
                    .map_err(|error| error.to_string())
            });
        self.corner
            .brightness
            .poll(items.contains(&Item::Brightness), now, |sender| {
                send_work(&mut self.brightness, brightness::Backend::start, |worker| {
                    worker.sample(self.brightness_connector.clone(), sender)
                })
            });
        for (item, sample) in [
            (Item::Sound, &mut self.corner.sound),
            (Item::Mic, &mut self.corner.mic),
        ] {
            sample.poll(items.contains(&item), now, |sender| {
                send_work(&mut self.volume, volume::Backend::start, |worker| {
                    worker.sample_mute(item == Item::Mic, sender)
                })
            });
        }
    }

    #[must_use]
    pub fn bar_corner(&self, clock: &str) -> String {
        self.settings()
            .bar_corner
            .items()
            .iter()
            .filter_map(|item| {
                Some(match item {
                    Item::Clock => clock.to_owned(),
                    Item::Date => self.quick_info.date(),
                    Item::Battery => format!("BAT {}%", self.corner.battery.value?),
                    Item::Brightness => format!("BRT {}%", self.corner.brightness.value?),
                    Item::Sound => if self.corner.sound.value? {
                        "SOUND MUTED"
                    } else {
                        "SOUND ON"
                    }
                    .into(),
                    Item::Mic => if self.corner.mic.value? {
                        "MIC MUTED"
                    } else {
                        "MIC ON"
                    }
                    .into(),
                })
            })
            .collect::<Vec<_>>()
            .join("  ")
    }
}
