use super::Effect;
use crate::pad::{PadFamily, Role};
use core::time::Duration;
use tehuti_protocol::{ButtonName, ButtonState, Event};

const VIEW_DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerButton {
    Left,
    Middle,
    Right,
}

/// Stick deflections after the device deadzone, in thousandths of full travel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sticks {
    pub left: (i16, i16),
    pub right: (i16, i16),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct State {
    pub(super) pad_family: PadFamily,
    active: bool,
    hold: Option<Duration>,
    toggled: bool,
    previous_tap: Option<Duration>,
    clicks: [bool; 2],
    pub(super) sticks: Sticks,
}

impl State {
    pub(super) const fn active(&self) -> bool {
        self.active
    }

    pub(super) fn button(&mut self, event: &Event, effects: &mut Vec<Effect>) -> bool {
        let Event::Button { name, state } = event else {
            return false;
        };
        if *name == ButtonName::Select {
            self.view_button(*state, effects);
            return true;
        }
        if !self.active {
            return false;
        }
        let (index, button) = if *name == self.pad_family.button(Role::Confirm) {
            (0, PointerButton::Left)
        } else if *name == self.pad_family.button(Role::Back) {
            (1, PointerButton::Right)
        } else {
            return false;
        };
        let pressed = *state == ButtonState::Pressed;
        if let Some(held) = self.clicks.get_mut(index)
            && *held != pressed
        {
            *held = pressed;
            effects.push(Effect::Click { button, pressed });
        }
        true
    }

    fn view_button(&mut self, state: ButtonState, effects: &mut Vec<Effect>) {
        match state {
            ButtonState::Pressed if self.hold.is_none() => {
                self.hold = Some(Duration::ZERO);
                self.toggled = self
                    .previous_tap
                    .take()
                    .is_some_and(|elapsed| elapsed <= VIEW_DOUBLE_TAP_WINDOW);
                if self.toggled {
                    self.toggle(effects);
                }
            }
            ButtonState::Released => {
                if let Some(held) = self.hold.take() {
                    self.previous_tap = if self.toggled { None } else { Some(held) };
                }
            }
            ButtonState::Pressed => {}
        }
    }

    pub(super) fn toggle(&mut self, effects: &mut Vec<Effect>) {
        self.release(effects);
        self.active = !self.active;
        effects.push(Effect::MouseMode(self.active));
    }

    pub(super) fn tick(
        &mut self,
        elapsed: Duration,
        left_stick_moves_pointer: bool,
        mapped_sticks: [bool; 2],
        effects: &mut Vec<Effect>,
    ) -> bool {
        let [left_mapped, right_mapped] = mapped_sticks;
        let unmapped = |mapped: bool, sample: (i16, i16)| if mapped { (0, 0) } else { sample };
        let left = unmapped(left_mapped, self.sticks.left);
        let right = unmapped(right_mapped, self.sticks.right);
        let single_tap = self.tick_view(elapsed);
        let nanos = i64::try_from(elapsed.as_nanos().min(100_000_000)).unwrap_or(100_000_000);
        let motion = |axis: i16| {
            let axis = i64::from(axis).clamp(-1000, 1000);
            i32::try_from(
                axis.saturating_mul(axis.abs())
                    .saturating_mul(nanos)
                    .saturating_div(1_000_000),
            )
            .unwrap_or(0)
        };
        if self.active {
            let (x, y) = left;
            if left_stick_moves_pointer && (x != 0 || y != 0) {
                effects.push(Effect::MovePointer {
                    x: motion(x),
                    y: motion(y),
                });
            }
        }
        let (scroll_x, scroll_y) = right;
        let scroll_x = if self.active { scroll_x } else { 0 };
        if scroll_x != 0 || scroll_y != 0 {
            effects.push(Effect::Scroll {
                x: motion(scroll_x).saturating_div(4).saturating_mul(3),
                y: motion(scroll_y).saturating_div(4).saturating_mul(3),
            });
        }
        single_tap
    }

    fn tick_view(&mut self, elapsed: Duration) -> bool {
        let mut single_tap = false;
        if let Some(hold) = &mut self.hold {
            *hold = hold.saturating_add(elapsed);
        }
        if let Some(previous) = &mut self.previous_tap {
            *previous = previous.saturating_add(elapsed);
            if *previous > VIEW_DOUBLE_TAP_WINDOW {
                self.previous_tap = None;
                single_tap = !self.active;
            }
        }
        single_tap
    }

    pub(super) fn release(&mut self, effects: &mut Vec<Effect>) {
        for (held, button) in self
            .clicks
            .iter_mut()
            .zip([PointerButton::Left, PointerButton::Right])
        {
            if core::mem::take(held) {
                effects.push(Effect::Click {
                    button,
                    pressed: false,
                });
            }
        }
    }

    pub(super) fn disconnect(&mut self, effects: &mut Vec<Effect>) {
        self.release(effects);
        if self.active {
            effects.push(Effect::MouseMode(false));
        }
        *self = Self::default();
    }
}
