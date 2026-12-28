use super::{ControllerInfo, Origin};
use crate::pad::PadFamily;
use core::time::Duration;
use tehuti_protocol::{ButtonName, ButtonState};

#[must_use]
pub const fn can_learn(button: ButtonName) -> bool {
    matches!(
        button,
        ButtonName::Record
            | ButtonName::Start
            | ButtonName::Paddle1
            | ButtonName::Paddle2
            | ButtonName::Paddle3
            | ButtonName::Paddle4
            | ButtonName::PadCode(_)
    )
}

#[must_use]
pub fn button_label(family: PadFamily, button: ButtonName) -> String {
    if let ButtonName::PadCode(code) = button {
        format!("Button {code}")
    } else {
        family.label(button).to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Listening {
    pub key: String,
    family: PadFamily,
    origin: Origin,
    elapsed: Duration,
    held: Option<(ButtonName, Duration)>,
    tap: Option<ButtonName>,
}

pub(super) enum Outcome {
    Wait,
    End,
    Save(ButtonName),
}

impl Listening {
    pub(super) fn new(pad: &ControllerInfo, family: PadFamily) -> Self {
        Self {
            key: pad.key.clone(),
            family: pad.controls.as_ref().map_or(family, |controls| controls.family),
            origin: pad.origin,
            elapsed: Duration::ZERO,
            held: None,
            tap: None,
        }
    }

    pub(super) fn expired(&mut self, elapsed: Duration, message: &mut String) -> bool {
        self.elapsed = self.elapsed.saturating_add(elapsed);
        if self.held.is_some() || self.elapsed < Duration::from_secs(10) {
            return false;
        }
        let connection = match self.origin {
            Origin::Bluetooth => "Bluetooth",
            Origin::Usb => "USB",
            Origin::Streamed => "streamed",
            Origin::Unknown => "unknown connection",
            Origin::Dongle | Origin::VirtualOther | Origin::Tehuti => self.origin.caption(),
        };
        *message = format!(
            "Nothing arrived from that button ({connection}).\nCheck the button in the pad maker's app or try another connection."
        );
        true
    }

    pub(super) fn button(&mut self, name: ButtonName, state: ButtonState, message: &mut String) -> Outcome {
        if state == ButtonState::Pressed {
            if name == self.family.button(crate::pad::Role::Back) {
                message.clear();
                return Outcome::End;
            }
            if !can_learn(name) {
                *message = format!(
                    "{} is taken. Hold another button and let go. B cancels.",
                    self.family.label(name)
                );
                self.tap = None;
            } else if self.held.is_none() {
                self.held = Some((name, self.elapsed));
                *message = format!(
                    "Holding {}. Let go to save. B cancels.",
                    button_label(self.family, name)
                );
            }
            return Outcome::Wait;
        }
        let Some((held, start)) = self.held else {
            return Outcome::Wait;
        };
        if held != name {
            return Outcome::Wait;
        }
        self.held = None;
        if self.elapsed.saturating_sub(start) > Duration::from_millis(50) {
            *message = format!("Hold {} to talk.", button_label(self.family, name));
            return Outcome::Save(name);
        }
        if self.tap.replace(name) == Some(name) {
            "This button only sends a tap, so it cannot be held to talk".clone_into(message);
            Outcome::End
        } else {
            "That was a tap. Hold the button again and let go. B cancels.".clone_into(message);
            Outcome::Wait
        }
    }
}
