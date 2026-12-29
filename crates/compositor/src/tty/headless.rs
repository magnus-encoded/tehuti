use core::{cell::RefCell, error::Error};
use std::{fs::OpenOptions, os::fd::OwnedFd, path::Path, rc::Rc, time::Instant};

use smithay::{
    backend::{
        allocator::gbm::{GbmBuffer, GbmDevice},
        drm::DrmNode,
        egl::EGLDevice,
        renderer::{
            gles::{GlesRenderer, ffi},
            multigpu::ApiDevice,
        },
        session::libseat::LibSeatSession,
    },
    output::{Mode as OutputMode, Output},
    reexports::{calloop::EventLoop, wayland_server::DisplayHandle},
    utils::DeviceFd,
};
use tehuti::{
    backend::{
        Backend,
        headless::{Mode, Pace, open_gpu, render_node, software_renderer},
    },
    frame::Damage,
    overlays::Overlays,
    pacing::Interval,
    state::Compositor,
};
use tracing::info;

use super::render::{self, Pass, Scanout};
use crate::LoopData;

struct Headless {
    gpu: Rc<RefCell<render::Device>>,
    buffers: [Scanout<GbmBuffer, ()>; 2],
    next: bool,
    drawn: u64,
    overlays: Overlays,
    output: Output,
    damage: Damage,
    pace: Pace,
    recovery: tehuti::frame_recovery::Recovery,
    idle_frame_callbacks: Interval,
    statistics: super::FrameStatistics,
}

struct Opened {
    device: render::Device,
    gbm: GbmDevice<DeviceFd>,
    node: DrmNode,
    renderer: String,
}

#[expect(unsafe_code, reason = "Smithay exposes the renderer name only through raw GL")]
fn renderer_name(renderer: &mut GlesRenderer) -> Result<String, Box<dyn Error>> {
    let name = renderer.with_context(|functions| {
        // SAFETY: `with_context` made this renderer's GL context current.
        let name = unsafe { functions.GetString(ffi::RENDERER) };
        (!name.is_null()).then(|| {
            // SAFETY: a non-null GetString result is a static NUL-terminated string of the context.
            unsafe { core::ffi::CStr::from_ptr(name.cast()) }
                .to_string_lossy()
                .into_owned()
        })
    })?;
    name.ok_or_else(|| "GL renderer name unavailable".into())
}

fn open(path: &Path) -> Result<(Opened, bool), Box<dyn Error>> {
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    let node = DrmNode::from_file(&file)?;
    let gbm = GbmDevice::new(DeviceFd::from(OwnedFd::from(file)))?;
    let mut device = render::open_device(gbm.clone(), node)?;
    let renderer = renderer_name(device.renderer_mut())?;
    let software = software_renderer(&renderer)
        || EGLDevice::device_for_display(device.renderer().egl_context().display())?.is_software();
    let opened = Opened {
        device,
        gbm,
        node,
        renderer,
    };
    Ok((opened, software))
}

fn create_output(
    mode: Mode,
    display: &DisplayHandle,
    compositor: &mut Compositor,
) -> Result<Output, Box<dyn Error>> {
    let (width, height) = mode.size();
    let output_mode = OutputMode {
        size: (i32::try_from(width)?, i32::try_from(height)?).into(),
        refresh: i32::try_from(mode.refresh().saturating_mul(1000))?,
    };
    let (output, _global) = tehuti::drm_hotplug::create_output(
        display,
        ("tehuti-headless", "Headless"),
        output_mode,
        tehuti::scale::from_env(output_mode.size.w),
    );
    compositor.space.map_output(&output, (0, 0));
    compositor.output = Some(output.clone());
    compositor.configure_display_modes(vec![format!("{width}x{height}@{}", mode.refresh())], 0);
    compositor.fill_output();
    Ok(output)
}

pub(super) fn insert(
    event_loop: &EventLoop<'static, LoopData>,
    display: &DisplayHandle,
    compositor: &mut Compositor,
) -> Result<crate::Redraw, Box<dyn Error>> {
    let mode = Mode::parse(std::env::var_os("TEHUTI_MODE").as_deref())?;
    let path = render_node(
        Path::new("/dev/dri"),
        std::env::var_os("TEHUTI_RENDER_NODE").as_deref().map(Path::new),
    )?;
    let Opened {
        mut device,
        gbm,
        node,
        renderer,
    } = open_gpu(&path, open)?;
    let buffers = render::offscreen_buffers(&mut device, gbm, mode.size())
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let gpu = Rc::new(RefCell::new(device));
    render::advertise_gpu(&gpu, Some(node.dev_id()), display, compositor)?;

    let output = create_output(mode, display, compositor)?;

    let seat = match Backend::Headless.join_seat(LibSeatSession::new())? {
        Some((session, notifier)) => {
            Backend::Headless.join_seat(crate::seat::insert(event_loop, session, notifier, |_, _| Ok(())))?
        }
        None => None,
    };
    info!(
        node = %path.display(),
        renderer,
        width = mode.size().0,
        height = mode.size().1,
        refresh_hz = mode.refresh(),
        hardware_input = seat.is_some(),
        "headless output drawn by GPU"
    );
    compositor.set_headless_output(path, seat.is_some());

    let headless = Rc::new(RefCell::new(Headless::new(gpu, buffers, output, mode)));
    let frames_handle = Rc::new(event_loop.handle());
    let frames = tehuti::frame_recovery::Driver::new(&frames_handle, &headless, event_loop.get_signal());
    let wallpaper_token = super::insert_wallpaper_redraw(event_loop, frames.clone())?;
    Ok(crate::Redraw {
        draw: Box::new(move |data: &mut LoopData| {
            let _owner = &frames_handle;
            frames.render(data, false);
        }),
        shutdown: Box::new(move |loop_to_stop, _| {
            let handle = loop_to_stop.handle();
            handle.remove(wallpaper_token);
            drop(headless);
            if let Some((seat_token, keyboard_token)) = seat {
                handle.remove(keyboard_token);
                handle.remove(seat_token);
            }
        }),
    })
}

impl Headless {
    fn new(
        gpu: Rc<RefCell<render::Device>>,
        buffers: [Scanout<GbmBuffer, ()>; 2],
        output: Output,
        mode: Mode,
    ) -> Self {
        Self {
            gpu,
            buffers,
            next: false,
            drawn: 0,
            overlays: Overlays::default(),
            damage: Damage::from_output(&output),
            output,
            pace: Pace::new(mode, Instant::now()),
            recovery: tehuti::frame_recovery::Recovery::default(),
            idle_frame_callbacks: Interval::new(tehuti::pacing::IDLE_FRAME_CALLBACK),
            statistics: super::FrameStatistics::new(),
        }
    }

    fn frame(&mut self, now: Instant, data: &mut LoopData) -> Result<bool, Box<dyn Error>> {
        let buffer = self
            .buffers
            .get_mut(usize::from(self.next))
            .ok_or("missing GPU buffer")?;
        let drawn = render::draw_buffer(
            self.gpu.borrow_mut().renderer_mut(),
            buffer,
            &mut self.overlays,
            &mut Pass {
                drawn: &mut self.drawn,
                full: false,
            },
            &self.output,
            &mut self.damage,
            &data.compositor,
        )?;
        self.statistics.count(drawn.is_some());
        let Some((notice_included, mut capture)) = drawn else {
            let callbacks = self.idle_frame_callbacks.due(now);
            data.compositor
                .frame_done(&self.output, &mut data.display, false, callbacks)?;
            return Ok(false);
        };
        capture.buffer = Some(buffer.dmabuf.clone());
        self.next = !self.next;
        self.idle_frame_callbacks.restart(now);
        data.compositor.complete_capture_frame(capture);
        data.compositor
            .frame_done(&self.output, &mut data.display, notice_included, true)?;
        Ok(true)
    }
}

impl tehuti::frame_recovery::Frames<LoopData> for Headless {
    fn render(&mut self, data: &mut LoopData, tick: bool) -> Result<Option<Instant>, Box<dyn Error>> {
        crate::poll_fixed_output_control(data);
        while data.compositor.take_settings_request().is_some() {
            data.compositor.display_mode_applied(Some(0));
        }
        let now = Instant::now();
        if self.recovery.waiting(now) || !self.pace.ready(now) {
            data.display.flush_clients()?;
            return Ok(None);
        }
        if tick {
            crate::advance_time(data);
        }
        if self.recovery.retrying() {
            self.damage = Damage::from_output(&self.output);
        }
        let result = self.frame(now, data);
        let drew = matches!(result, Ok(true));
        let retry = self
            .recovery
            .finish(now, result.map(|_| ()), || ())
            .inspect_err(|_| data.frames = crate::Frames::Failed)?;
        Ok(retry.or_else(|| drew.then(|| self.pace.drew(now))))
    }
}
