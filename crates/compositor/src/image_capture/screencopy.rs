use std::sync::Mutex;

use smithay::{
    output::Output,
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self as frame, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self as manager, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            protocol::wl_shm::Format,
        },
    },
    utils::Transform,
};

use super::{CaptureTarget, capture, presentation_time};
use crate::state::Compositor;

const FORMAT: Format = Format::Argb8888;

#[derive(Debug)]
enum Frame {
    Pending { target: CaptureTarget, stride: u32 },
    Unavailable,
    Used,
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let _manager = data_init.init(resource, ());
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for Compositor {
    fn request(
        state: &mut Self,
        client: &Client,
        manager: &ZwlrScreencopyManagerV1,
        request: manager::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let (frame, output) = match request {
            manager::Request::CaptureOutput { frame, output, .. } => (frame, Output::from_resource(&output)),
            manager::Request::CaptureOutputRegion { frame, .. } => (frame, None),
            manager::Request::Destroy => return,
            _ => {
                tracing::debug!("unknown screencopy manager request");
                return;
            }
        };
        if !state.capture_sessions.allow_session(client) {
            let _frame = data_init.init(frame, Mutex::new(Frame::Unavailable));
            manager.post_error(0_u32, "capture session limit exceeded");
            return;
        }
        let target = output
            .and_then(CaptureTarget::new)
            .filter(|target| target.current(state.output.as_ref()));
        let frame = if let Some(target) = target
            && let Some(stride) = target.size.0.checked_mul(4)
        {
            let (width, height) = target.size;
            let frame = data_init.init(frame, Mutex::new(Frame::Pending { target, stride }));
            frame.buffer(FORMAT, width, height, stride);
            if frame.version() >= 3 {
                frame.buffer_done();
            }
            frame
        } else {
            let frame = data_init.init(frame, Mutex::new(Frame::Unavailable));
            frame.failed();
            frame
        };
        state.capture_sessions.screencopies.push(frame);
    }
}

pub(super) fn fail_if_stale(frame: &ZwlrScreencopyFrameV1, output: Option<&Output>) {
    if let Some(data) = frame.data::<Mutex<Frame>>()
        && let Ok(mut pending) = data.lock()
        && let Frame::Pending { target, .. } = &*pending
        && !target.current(output)
    {
        *pending = Frame::Unavailable;
        frame.failed();
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, Mutex<Frame>> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: frame::Request,
        data: &Mutex<Frame>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let (buffer, damage) = match request {
            frame::Request::Copy { buffer } => (buffer, false),
            frame::Request::CopyWithDamage { buffer } => (buffer, true),
            frame::Request::Destroy => return,
            _ => {
                tracing::debug!("unknown screencopy frame request");
                return;
            }
        };
        let Ok(mut pending) = data.lock() else {
            frame.failed();
            return;
        };
        let (target, stride) = match core::mem::replace(&mut *pending, Frame::Used) {
            Frame::Pending { target, stride } => (target, stride),
            Frame::Unavailable => return,
            Frame::Used => {
                frame.post_error(frame::Error::AlreadyUsed, "frame was already used");
                return;
            }
        };
        drop(pending);
        if capture(state, &target, &buffer, Some((FORMAT, stride))).is_err() {
            frame.failed();
            return;
        }
        let flags = if target.output.current_transform() == Transform::Flipped180 {
            frame::Flags::YInvert
        } else {
            frame::Flags::empty()
        };
        frame.flags(flags);
        if damage {
            frame.damage(0, 0, target.size.0, target.size.1);
        }
        let (seconds_high, seconds_low, nanos) = presentation_time();
        frame.ready(seconds_high, seconds_low, nanos);
    }
}
