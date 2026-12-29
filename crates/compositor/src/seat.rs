use crate::LoopData;
use core::{cell::RefCell, error::Error, time::Duration};
use smithay::{
    backend::session::{
        Event, Session,
        libseat::{LibSeatSession, LibSeatSessionNotifier},
    },
    reexports::calloop::{EventLoop, RegistrationToken},
};
use std::rc::Rc;
use tehuti::state::Compositor;
use tracing::{info, warn};

struct Input {
    keyboard: tehuti::backend::EscapeKeyboard,
    keyboard_seen: bool,
    libinput: smithay::reexports::input::Libinput,
    session: LibSeatSession,
}

#[expect(
    clippy::redundant_pub_crate,
    reason = "conflicts with the workspace unreachable_pub lint"
)]
pub(crate) fn insert(
    event_loop: &EventLoop<LoopData>,
    session: LibSeatSession,
    notifier: LibSeatSessionNotifier,
    mut display_event: impl FnMut(Event, &mut Compositor) -> Result<(), Box<dyn Error>> + 'static,
) -> Result<(RegistrationToken, RegistrationToken), Box<dyn Error>> {
    let input = Rc::new(RefCell::new(Input {
        keyboard: tehuti::backend::EscapeKeyboard::default(),
        keyboard_seen: false,
        libinput: create_libinput(&session)?,
        session,
    }));
    let seat_input = Rc::downgrade(&input);
    let weak_handle = event_loop.handle().downgrade();
    let stop = event_loop.get_signal();
    let seat_token = event_loop
        .handle()
        .insert_source(notifier, move |event, (), data| {
            let Some(seat_input) = seat_input.upgrade() else {
                return;
            };
            let mut input = seat_input.borrow_mut();
            match event {
                Event::PauseSession => {
                    data.compositor.set_hardware_input(false);
                    data.compositor.release_host_keys();
                    input.keyboard = tehuti::backend::EscapeKeyboard::default();
                    input.libinput.suspend();
                    if data.compositor.headless_output().is_some() {
                        return;
                    }
                    data.seat_active = false;
                    data.controllers.clear();
                    data.compositor
                        .controller_input(tehuti_core::controller::Input::Disconnected);
                    for (_, token) in core::mem::take(&mut data.controller_tokens) {
                        if let Some(handle) = weak_handle.upgrade() {
                            handle.remove(token);
                        }
                    }
                    data.discovery = tehuti::controller::Discovery::Searching {
                        retry_at: Duration::ZERO,
                    };
                    if let Err(error) = display_event(Event::PauseSession, &mut data.compositor) {
                        warn!(%error, "display pause failed");
                    }
                }
                Event::ActivateSession => match display_event(Event::ActivateSession, &mut data.compositor) {
                    Ok(()) => {
                        if let Err(error) = input.libinput.resume() {
                            warn!(?error, "keyboard resume failed");
                            data.compositor.set_hardware_input(false);
                            if data.compositor.headless_output().is_none() {
                                stop.stop();
                            }
                        } else {
                            data.compositor.set_hardware_input(true);
                        }
                        data.seat_active = true;
                        data.pacing.input_arrived = true;
                        data.rescan_controller = true;
                    }
                    Err(error) => {
                        warn!(%error, "DRM resume failed");
                        stop.stop();
                    }
                },
            }
        })?;
    match insert_keyboard(event_loop, &input) {
        Ok(keyboard_token) => Ok((seat_token, keyboard_token)),
        Err(error) => {
            drop(input);
            event_loop.handle().remove(seat_token);
            Err(error)
        }
    }
}

fn create_libinput(session: &LibSeatSession) -> Result<smithay::reexports::input::Libinput, Box<dyn Error>> {
    let mut libinput = smithay::reexports::input::Libinput::new_with_udev(
        smithay::backend::libinput::LibinputSessionInterface::from(session.clone()),
    );
    libinput
        .udev_assign_seat(&session.seat())
        .map_err(|()| "libinput seat assignment failed")?;
    Ok(libinput)
}

/// Scroll distance in pixels: touchpads report pixels, wheels report 120ths of a notch (15 px).
fn axis_pixels<B: smithay::backend::input::InputBackend>(
    event: &impl smithay::backend::input::PointerAxisEvent<B>,
    axis: smithay::backend::input::Axis,
) -> f64 {
    scroll_pixels(event.amount(axis), event.amount_v120(axis))
}

/// Prefers the continuous amount; otherwise 120ths of a notch at 15 px per notch.
#[expect(clippy::float_arithmetic, reason = "wheel notches convert to pixels")]
fn scroll_pixels(amount: Option<f64>, v120: Option<f64>) -> f64 {
    amount
        .or_else(|| v120.map(|notches| notches / 8.0))
        .unwrap_or(0.0)
}

/// Routes a physical mouse event to the focused application's pointer.
fn host_pointer_event(
    data: &mut LoopData,
    event: smithay::backend::input::InputEvent<smithay::backend::libinput::LibinputInputBackend>,
) {
    use smithay::backend::input::{
        AbsolutePositionEvent, Axis, ButtonState, InputEvent, PointerButtonEvent, PointerMotionEvent,
    };
    if let InputEvent::PointerMotion { event } = event {
        data.compositor
            .host_pointer_motion(event.delta_x(), event.delta_y());
    } else if let InputEvent::PointerMotionAbsolute { event } = event {
        data.compositor
            .host_pointer_absolute(event.x_transformed(1), event.y_transformed(1));
    } else if let InputEvent::PointerButton { event } = event {
        let Some(button) = tehuti::input::pointer_button(event.button_code()) else {
            return;
        };
        data.compositor
            .host_pointer_button(button, event.state() == ButtonState::Pressed);
    } else if let InputEvent::PointerAxis { event } = event {
        data.compositor.host_pointer_scroll(
            axis_pixels(&event, Axis::Horizontal),
            axis_pixels(&event, Axis::Vertical),
        );
    } else {
        return;
    }
    data.pacing.input_arrived = true;
}

fn insert_keyboard(
    event_loop: &EventLoop<LoopData>,
    input: &Rc<RefCell<Input>>,
) -> Result<RegistrationToken, Box<dyn Error>> {
    let keyboard_input = input.clone();
    let keyboard_stop = event_loop.get_signal();
    let input_backend =
        smithay::backend::libinput::LibinputInputBackend::new(input.borrow().libinput.clone());
    let input_token = event_loop
        .handle()
        .insert_source(input_backend, move |event, (), data| {
            use smithay::backend::input::{InputEvent, KeyState, KeyboardKeyEvent};
            if !data.seat_active {
                return;
            }
            if let InputEvent::DeviceAdded { device } = &event {
                info!(name = %smithay::backend::input::Device::name(device), "input device added");
            }
            if let InputEvent::Keyboard { event } = event {
                if !keyboard_input.borrow().keyboard_seen {
                    info!("keyboard input resumed");
                    keyboard_input.borrow_mut().keyboard_seen = true;
                }
                let key = u32::from(event.key_code()).saturating_sub(8);
                let escape = keyboard_input
                    .borrow_mut()
                    .keyboard
                    .key(key, event.state() == KeyState::Pressed);
                match escape {
                    Some(tehuti::backend::Escape::Stop) => {
                        data.log_out = true;
                        keyboard_stop.stop();
                    }
                    Some(tehuti::backend::Escape::ChangeVt(number)) => {
                        if let Err(error) = keyboard_input.borrow_mut().session.change_vt(number) {
                            warn!(%error, "VT switch failed");
                        }
                    }
                    None => {
                        data.compositor
                            .host_key(event.key_code(), event.state() == KeyState::Pressed);
                        data.pacing.input_arrived = true;
                    }
                }
            } else if let InputEvent::DeviceRemoved { device } = &event {
                info!(name = %smithay::backend::input::Device::name(device), "input device removed");
                keyboard_input.borrow_mut().keyboard_seen = false;
                keyboard_input.borrow_mut().keyboard = tehuti::backend::EscapeKeyboard::default();
                data.compositor.release_host_keys();
            } else {
                host_pointer_event(data, event);
            }
        })?;
    Ok(input_token)
}

#[cfg(test)]
mod tests {
    use super::scroll_pixels;

    #[test]
    fn scroll_prefers_pixels_then_wheel_notches() {
        assert_eq!(scroll_pixels(Some(4.5), Some(120.0)).to_bits(), 4.5_f64.to_bits());
        assert_eq!(scroll_pixels(None, Some(120.0)).to_bits(), 15.0_f64.to_bits());
        assert_eq!(scroll_pixels(None, Some(-60.0)).to_bits(), (-7.5_f64).to_bits());
        assert_eq!(scroll_pixels(None, None).to_bits(), 0.0_f64.to_bits());
    }
}
