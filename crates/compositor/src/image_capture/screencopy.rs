use std::sync::Mutex;

use smithay::{
    backend::allocator::{Buffer, Fourcc},
    output::Output,
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self as frame, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self as manager, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            protocol::{wl_buffer::WlBuffer, wl_shm::Format},
        },
    },
    utils::Transform,
    wayland::dmabuf::get_dmabuf,
};

use super::{CaptureTarget, capture, presentation_time};
use crate::state::Compositor;

const FORMAT: Format = Format::Argb8888;

#[derive(Debug)]
enum Frame {
    Pending {
        target: CaptureTarget,
        stride: u32,
        gpu: Option<Fourcc>,
    },
    Waiting(CopyRequest),
    Writing(CopyRequest),
    Unavailable,
    Used,
}

#[derive(Debug)]
struct CopyRequest {
    target: CaptureTarget,
    stride: u32,
    buffer: WlBuffer,
    damage: bool,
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
            let gpu = state
                .capture_sessions
                .gpu
                .format()
                .filter(|_| manager.version() >= 3);
            let frame = data_init.init(frame, Mutex::new(Frame::Pending { target, stride, gpu }));
            frame.buffer(FORMAT, width, height, stride);
            if frame.version() >= 3 {
                if let Some(format) = gpu {
                    #[expect(clippy::as_conversions, reason = "DRM fourcc is a repr(u32) protocol code")]
                    frame.linux_dmabuf(format as u32, width, height);
                }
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
        && let Frame::Pending { target, .. }
        | Frame::Waiting(CopyRequest { target, .. })
        | Frame::Writing(CopyRequest { target, .. }) = &*pending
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
        message: frame::Request,
        data: &Mutex<Frame>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let (buffer, damage) = match message {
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
        let (target, stride, gpu) = match core::mem::replace(&mut *pending, Frame::Used) {
            Frame::Pending { target, stride, gpu } => (target, stride, gpu),
            Frame::Unavailable => return,
            Frame::Waiting(_) | Frame::Writing(_) | Frame::Used => {
                frame.post_error(frame::Error::AlreadyUsed, "frame was already used");
                return;
            }
        };
        let request = CopyRequest {
            target,
            stride,
            buffer,
            damage,
        };
        if !request.allowed(state) || !request.matches_offer(gpu) {
            frame.failed();
        } else if damage {
            *pending = Frame::Waiting(request);
        } else {
            request.copy(state, frame, &mut pending);
        }
    }
}

pub(super) fn changed(state: &Compositor, frame: &ZwlrScreencopyFrameV1) {
    if frame.is_alive()
        && let Some(data) = frame.data::<Mutex<Frame>>()
        && let Ok(mut pending) = data.lock()
        && matches!(*pending, Frame::Waiting(_))
        && let Frame::Waiting(request) = core::mem::replace(&mut *pending, Frame::Used)
    {
        request.copy(state, frame, &mut pending);
    }
}

fn finish_write(state: &Compositor, frame: &ZwlrScreencopyFrameV1, written: bool) {
    if let Some(data) = frame.data::<Mutex<Frame>>()
        && let Ok(mut pending) = data.lock()
        && matches!(*pending, Frame::Writing(_))
        && let Frame::Writing(request) = core::mem::replace(&mut *pending, Frame::Used)
    {
        if written {
            request.ready(state, frame);
        } else {
            frame.failed();
        }
    }
}

impl CopyRequest {
    fn allowed(&self, state: &Compositor) -> bool {
        self.target.current(state.output.as_ref()) && self.buffer.is_alive() && !state.capture_refused()
    }

    fn matches_offer(&self, gpu: Option<Fourcc>) -> bool {
        if let Ok(buffer) = get_dmabuf(&self.buffer) {
            return Some(buffer.format().code) == gpu
                && (buffer.width(), buffer.height()) == self.target.size;
        }
        smithay::wayland::shm::with_buffer_contents(&self.buffer, |_, _, data| {
            data.format == FORMAT
                && u32::try_from(data.stride) == Ok(self.stride)
                && u32::try_from(data.width) == Ok(self.target.size.0)
                && u32::try_from(data.height) == Ok(self.target.size.1)
        })
        .unwrap_or(false)
    }

    fn copy(self, state: &Compositor, frame: &ZwlrScreencopyFrameV1, pending: &mut Frame) {
        if !self.allowed(state) {
            frame.failed();
            return;
        }
        if let Ok(buffer) = get_dmabuf(&self.buffer) {
            let gpu = &state.capture_sessions.gpu;
            let Ok(sync) = gpu.copy(buffer) else {
                frame.failed();
                return;
            };
            let weak = frame.downgrade();
            if !sync.is_reached() {
                if gpu.watch(
                    &sync,
                    Box::new(move |current, written| {
                        if let Ok(live) = weak.upgrade() {
                            finish_write(current, &live, written);
                        }
                    }),
                ) {
                    *pending = Frame::Writing(self);
                } else {
                    frame.failed();
                }
                return;
            }
        } else if capture(state, &self.target, &self.buffer, Some((FORMAT, self.stride))).is_err() {
            frame.failed();
            return;
        }
        self.ready(state, frame);
    }

    fn ready(&self, state: &Compositor, frame: &ZwlrScreencopyFrameV1) {
        if !self.allowed(state) {
            frame.failed();
            return;
        }
        let flags = if self.target.output.current_transform() == Transform::Flipped180 {
            frame::Flags::YInvert
        } else {
            frame::Flags::empty()
        };
        frame.flags(flags);
        if self.damage {
            frame.damage(0, 0, self.target.size.0, self.target.size.1);
        }
        let (seconds_high, seconds_low, nanos) = presentation_time();
        frame.ready(seconds_high, seconds_low, nanos);
    }
}
