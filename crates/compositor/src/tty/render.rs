//! GPU and software buffers share the same DRM page-flip path.

use core::{cell::RefCell, error::Error};
use std::{os::fd::AsFd, rc::Rc};

use smithay::{
    backend::{
        allocator::{
            Allocator, Fourcc, Modifier,
            dmabuf::{AsDmabuf, Dmabuf},
            dumb::{DumbAllocator, DumbBuffer},
            gbm::{GbmAllocator, GbmBuffer, GbmBufferFlags, GbmDevice},
        },
        drm::{
            DrmDeviceFd, DrmNode, DrmSurface,
            dumb::{DumbFramebuffer, framebuffer_from_dumb_buffer},
            gbm::{GbmFramebuffer, framebuffer_from_bo},
        },
        renderer::{
            Bind, ImportAll, ImportDma, ImportMem, Renderer,
            gles::{Capability, GlesRenderer},
            multigpu::{
                ApiDevice, GraphicsApi,
                gbm::{GbmGlesBackend, GbmGlesDevice},
            },
            pixman::PixmanRenderer,
        },
    },
    output::Output,
    reexports::{drm::control::framebuffer, wayland_server::DisplayHandle},
};
use tehuti::{
    frame::Damage,
    image_capture::CompletedFrame,
    overlays::Overlays,
    rendering::{Rendering, scanout_formats},
    state::Compositor,
};

pub(super) struct Scanout<Buffer, Framebuffer> {
    framebuffer: Framebuffer,
    pub(super) dmabuf: Dmabuf,
    _buffer: Buffer,
    /// The drawn-frame count when this buffer was last drawn.
    drawn_at: Option<u64>,
}

pub(super) type Device = GbmGlesDevice<GlesRenderer>;

pub(super) struct Gpu {
    device: Rc<RefCell<Device>>,
    buffers: [Scanout<GbmBuffer, GbmFramebuffer>; 2],
    overlays: Overlays,
}

pub(super) struct Software {
    renderer: PixmanRenderer,
    buffers: [Scanout<DumbBuffer, DumbFramebuffer>; 2],
    overlays: Overlays,
}

/// A frame to scan out, or none when nothing on the output changed.
pub(super) struct Drawn {
    pub(super) framebuffer: framebuffer::Handle,
    pub(super) notice_included: bool,
    pub(super) capture: CompletedFrame,
}

/// How a frame is drawn: the drawn-frame count, and whether to redraw everything.
pub(super) struct Pass<'counter> {
    pub(super) drawn: &'counter mut u64,
    pub(super) full: bool,
}

pub(super) type DrmRendering = Rendering<Gpu, Software>;

pub(super) fn create(device_fd: &DrmDeviceFd, surface: &DrmSurface) -> Result<DrmRendering, Box<dyn Error>> {
    tehuti::rendering::initialize(
        || create_gpu(device_fd, surface),
        || create_software(device_fd, surface),
    )
}

pub(super) fn open_device<File: AsFd + Clone + Send + 'static>(
    gbm: GbmDevice<File>,
    node: DrmNode,
) -> Result<Device, Box<dyn Error>> {
    let mut api: GbmGlesBackend<GlesRenderer, File> = GbmGlesBackend::default();
    api.add_node(node, gbm)?;
    let mut devices = Vec::new();
    api.enumerate(&mut devices)?;
    devices
        .pop()
        .ok_or_else(|| "EGL/GLES renderer initialization failed".into())
}

pub(super) fn offscreen_buffers<File: AsFd + 'static>(
    device: &mut Device,
    gbm: GbmDevice<File>,
    (width, height): (u32, u32),
) -> Result<[Scanout<GbmBuffer, ()>; 2], Box<dyn Error>> {
    let mut allocator = GbmAllocator::new(gbm, GbmBufferFlags::RENDERING);
    for code in [Fourcc::Xrgb8888, Fourcc::Argb8888] {
        let modifiers: Vec<_> = device
            .renderer()
            .egl_context()
            .dmabuf_render_formats()
            .iter()
            .filter(|format| format.code == code)
            .map(|format| format.modifier)
            .collect();
        if modifiers.is_empty() {
            continue;
        }
        let mut allocate = || -> Result<_, Box<dyn Error>> {
            let buffer = allocator.create_buffer(width, height, code, &modifiers)?;
            let mut dmabuf = buffer.export()?;
            let target = device.renderer_mut().bind(&mut dmabuf)?;
            drop(target);
            Ok(Scanout {
                framebuffer: (),
                dmabuf,
                _buffer: buffer,
                drawn_at: None,
            })
        };
        match allocate().and_then(|first| allocate().map(|second| [first, second])) {
            Ok(buffers) => return Ok(buffers),
            Err(error) => tracing::debug!(?code, %error, "GPU buffer format unavailable"),
        }
    }
    Err("no usable GBM/EGL render format".into())
}

fn create_gpu(device_fd: &DrmDeviceFd, surface: &DrmSurface) -> Result<Gpu, Box<dyn Error>> {
    let gbm = GbmDevice::new(device_fd.clone())?;
    let mut device = open_device(gbm.clone(), DrmNode::from_file(device_fd)?)?;
    let formats = scanout_formats(
        device.renderer().egl_context().dmabuf_render_formats(),
        &surface.plane_info().formats,
    );
    if let Some(reason) = tehuti::rendering::scanout_mismatch(
        device.renderer().egl_context().dmabuf_render_formats(),
        &surface.plane_info().formats,
    ) {
        tracing::warn!(%reason, "GPU scanout format mismatch");
    }
    let mut allocator = GbmAllocator::new(gbm, GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
    let (width, height) = surface.pending_mode().size();
    for format in formats {
        let mut allocate = || -> Result<_, Box<dyn Error>> {
            let buffer = allocator.create_buffer(
                u32::from(width),
                u32::from(height),
                format.code,
                &[format.modifier],
            )?;
            let framebuffer = framebuffer_from_bo(device_fd, &buffer, false)?;
            let mut dmabuf = buffer.export()?;
            let target = device.renderer_mut().bind(&mut dmabuf)?;
            drop(target);
            surface.test_state([super::plane(surface, *framebuffer.as_ref())], true)?;
            Ok(Scanout {
                framebuffer,
                dmabuf,
                _buffer: buffer,
                drawn_at: None,
            })
        };
        match allocate().and_then(|first| allocate().map(|second| [first, second])) {
            Ok(buffers) => {
                return Ok(Gpu {
                    device: Rc::new(RefCell::new(device)),
                    buffers,
                    overlays: Overlays::default(),
                });
            }
            Err(error) => tracing::debug!(?format, %error, "GPU scanout format unavailable"),
        }
    }
    Err("no usable GBM/EGL scanout format".into())
}

fn create_software(device_fd: &DrmDeviceFd, surface: &DrmSurface) -> Result<Software, Box<dyn Error>> {
    let mut allocator = DumbAllocator::new(device_fd.clone());
    let (width, height) = surface.pending_mode().size();
    let mut allocate = || -> Result<_, Box<dyn Error>> {
        let buffer = allocator.create_buffer(
            u32::from(width),
            u32::from(height),
            Fourcc::Argb8888,
            &[Modifier::Linear],
        )?;
        Ok(Scanout {
            framebuffer: framebuffer_from_dumb_buffer(device_fd, &buffer, true)?,
            dmabuf: buffer.export()?,
            _buffer: buffer,
            drawn_at: None,
        })
    };
    Ok(Software {
        renderer: PixmanRenderer::new()?,
        buffers: [allocate()?, allocate()?],
        overlays: Overlays::default(),
    })
}

pub(super) fn advertise(
    rendering: &mut DrmRendering,
    display: &DisplayHandle,
    compositor: &mut Compositor,
) -> Result<(), Box<dyn Error>> {
    match rendering {
        Rendering::Gles(gpu) => advertise_gpu(&gpu.device, None, display, compositor),
        Rendering::Pixman(_) => {
            compositor.clear_capture_source();
            compositor.disable_dmabuf(display);
            Ok(())
        }
    }
}

pub(super) fn advertise_gpu(
    gpu: &Rc<RefCell<Device>>,
    node: Option<libc::dev_t>,
    display: &DisplayHandle,
    compositor: &mut Compositor,
) -> Result<(), Box<dyn Error>> {
    compositor.clear_capture_source();
    compositor.set_capture_source(gpu, |device, compositor, clock| {
        tehuti::rendering::capture_frame(device.renderer_mut(), compositor, clock)
    });
    let (formats, render_device) =
        tehuti::rendering::client_formats(gpu.borrow_mut().renderer_mut(), display);
    compositor.enable_dmabuf_on(
        display,
        formats.iter().copied(),
        render_device.or(node),
        gpu,
        |device, dmabuf| {
            device
                .renderer_mut()
                .import_dmabuf(dmabuf, None)
                .inspect_err(|error| tracing::warn!(%error, "DRM client dmabuf import failed"))
                .is_ok()
        },
    )?;
    let current = gpu.borrow();
    let renderer = current.renderer();
    if !renderer.capabilities().contains(&Capability::Blit) {
        return Ok(());
    }
    let render_formats = renderer.egl_context().dmabuf_render_formats();
    let weak = Rc::downgrade(gpu);
    compositor.set_gpu_capture_source(render_formats.iter().copied(), move |source, destination| {
        let device = weak.upgrade().ok_or("capture renderer unavailable")?;
        let mut device = device.try_borrow_mut()?;
        tehuti::image_capture::blit_frame(device.renderer_mut(), source, destination)
    });
    Ok(())
}

/// Draws the damage since `buffer` last held a frame; `None` when nothing changed.
/// A GLES draw failure switches to pixman and redraws; the flag says it did.
pub(super) fn draw(
    rendering: &mut DrmRendering,
    next: bool,
    pass: &mut Pass<'_>,
    output: &Output,
    damage: &mut Damage,
    compositor: &Compositor,
    fallback: (&DrmDeviceFd, &DrmSurface),
) -> Result<(Option<Drawn>, bool), Box<dyn Error>> {
    let switched = core::cell::Cell::new(false);
    let drawn = tehuti::rendering::draw_with_fall_back(
        rendering,
        |rendering| {
            if switched.get() {
                // The failed frame may have been counted; start the pixman buffers fresh.
                pass.full = true;
                *damage = Damage::from_output(output);
            }
            draw_once(rendering, next, pass, output, damage, compositor)
        },
        || create_software(fallback.0, fallback.1),
        |_| switched.set(true),
    )?;
    let switched = switched.get();
    Ok((drawn, switched))
}

fn draw_once(
    rendering: &mut DrmRendering,
    next: bool,
    pass: &mut Pass<'_>,
    output: &Output,
    damage: &mut Damage,
    compositor: &Compositor,
) -> Result<Option<Drawn>, Box<dyn Error>> {
    match rendering {
        Rendering::Gles(gpu) => {
            let buffer = gpu
                .buffers
                .get_mut(usize::from(next))
                .ok_or("missing GPU scanout buffer")?;
            let notice = draw_buffer(
                gpu.device.borrow_mut().renderer_mut(),
                buffer,
                &mut gpu.overlays,
                pass,
                output,
                damage,
                compositor,
            )?;
            Ok(notice.map(|(notice_included, mut capture)| {
                capture.buffer = Some(buffer.dmabuf.clone());
                Drawn {
                    capture,
                    framebuffer: *buffer.framebuffer.as_ref(),
                    notice_included,
                }
            }))
        }
        Rendering::Pixman(software) => {
            let buffer = software
                .buffers
                .get_mut(usize::from(next))
                .ok_or("missing pixman scanout buffer")?;
            let notice = draw_buffer(
                &mut software.renderer,
                buffer,
                &mut software.overlays,
                pass,
                output,
                damage,
                compositor,
            )?;
            Ok(notice.map(|(notice_included, capture)| Drawn {
                capture,
                framebuffer: *buffer.framebuffer.as_ref(),
                notice_included,
            }))
        }
    }
}

/// Whether the drawn frame shows a notice, or `None` when the damage tracker found no change.
pub(super) fn draw_buffer<R, B, F>(
    renderer: &mut R,
    buffer: &mut Scanout<B, F>,
    overlays: &mut Overlays,
    pass: &mut Pass<'_>,
    output: &Output,
    damage: &mut Damage,
    compositor: &Compositor,
) -> Result<Option<(bool, CompletedFrame)>, Box<dyn Error>>
where
    R: Renderer + ImportAll + ImportMem + Bind<Dmabuf>,
    R::TextureId: Send + Clone + 'static,
    R::Error: 'static,
{
    let age = tehuti::pacing::buffer_age(*pass.drawn, buffer.drawn_at, pass.full);
    let mut target = renderer.bind(&mut buffer.dmabuf)?;
    let outcome = compositor
        .frame(
            renderer,
            &mut target,
            &mut tehuti::frame::Surface {
                output,
                overlays,
                damage: &mut *damage,
                age,
            },
        )
        .and_then(|frame| {
            frame.sync.wait()?;
            Ok(frame)
        });
    let overlay = match outcome {
        Ok(frame) if !frame.drew => return Ok(None),
        Ok(frame) => frame,
        Err(error) => {
            // The tracker may have counted this frame, so its history and the buffers disagree.
            *damage = Damage::from_output(output);
            return Err(error);
        }
    };
    buffer.drawn_at = Some(*pass.drawn);
    *pass.drawn = pass.drawn.saturating_add(1);
    Ok(Some((overlay.notice_included, overlay.capture)))
}
