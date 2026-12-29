use core::{cell::Cell, time::Duration};
use std::{
    os::fd::{AsFd, OwnedFd},
    rc::Rc,
    time::Instant,
};

use smithay::{
    backend::{
        allocator::{
            Format, Fourcc, Modifier,
            dmabuf::{Dmabuf, DmabufFlags},
        },
        renderer::{
            Bind, Offscreen,
            pixman::PixmanRenderer,
            sync::{Fence, Interrupted, SyncPoint},
        },
    },
    output::Mode,
    reexports::wayland_server::Display,
    utils::Transform,
};
use tehuti::{image_capture::CompletedFrame, state::Compositor};
use wayland_client::{WEnum, delegate_noop, protocol::wl_buffer::WlBuffer};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};

use super::{App, Client, Event, Flags, Request, map_window};
use crate::image_capture::{run_configured, show_secret};

delegate_noop!(App: ignore ZwpLinuxDmabufV1);
delegate_noop!(App: ignore ZwpLinuxBufferParamsV1);

const XRGB: u32 = u32::from_le_bytes(*b"XR24");
const ARGB: u32 = u32::from_le_bytes(*b"AR24");

fn completed(changed: bool) -> CompletedFrame {
    let mut builder = Dmabuf::builder(
        (1280, 720),
        Fourcc::Xrgb8888,
        Modifier::Linear,
        DmabufFlags::empty(),
    );
    assert!(builder.add_plane(tempfile::tempfile().unwrap().into(), 0, 0, 5120));
    CompletedFrame {
        buffer: Some(builder.build().unwrap()),
        secret: false,
        changed,
    }
}

fn enable(
    state: &mut Compositor,
    display: &Display<Compositor>,
    copy: impl Fn(&Dmabuf, &Dmabuf) -> Result<SyncPoint, Box<dyn core::error::Error>> + 'static,
) {
    let formats = [Fourcc::Xrgb8888, Fourcc::Argb8888].map(|code| Format {
        code,
        modifier: Modifier::Linear,
    });
    state
        .enable_dmabuf(&display.handle(), formats, None, |_| true)
        .unwrap();
    state.set_gpu_capture_source(formats, copy);
    state.complete_capture_frame(completed(true));
}

impl Client {
    fn gpu_buffer(&self, width: i32, format: u32, marker: u8) -> WlBuffer {
        let handle = self.queue.handle();
        let global: ZwpLinuxDmabufV1 = self.globals.bind(&handle, 3..=3, ()).unwrap();
        let file = tempfile::tempfile().unwrap();
        file.set_len(5120 * 720).unwrap();
        assert_eq!(rustix::io::pwrite(&file, &[marker], 0).unwrap(), 1);
        let params = global.create_params(&handle, ());
        params.add(file.as_fd(), 0, 0, 5120, 0, 0);
        let buffer = params.create_immed(
            width,
            720,
            format,
            zwp_linux_buffer_params_v1::Flags::empty(),
            &handle,
            (),
        );
        params.destroy();
        global.destroy();
        buffer
    }

    fn events(&mut self) -> Vec<Event> {
        self.roundtrip();
        core::mem::take(&mut self.app.events)
    }

    fn copy_both(&mut self, damage: bool) {
        let shm = self.frame();
        let (_file, buffer) = self.buffer(3, Request::Exact);
        let gpu = self.frame();
        self.roundtrip();
        self.app.events.clear();
        let dmabuf = self.gpu_buffer(1280, XRGB, 1);
        if damage {
            shm.copy_with_damage(&buffer);
            gpu.copy_with_damage(&dmabuf);
        } else {
            shm.copy(&buffer);
            gpu.copy(&dmabuf);
        }
    }
}

fn marker(buffer: &Dmabuf) -> u8 {
    let mut bytes = [0];
    assert_eq!(
        rustix::io::pread(buffer.handles().next().unwrap(), &mut bytes, 0).unwrap(),
        1
    );
    bytes[0]
}

pub(crate) fn check_offer(version: u32, gpu: bool) {
    let (events, _) = run_configured(
        false,
        move |stream, _, _, _| {
            let mut client = Client::connect(stream, version);
            let _frame = client.frame();
            client.events()
        },
        |state, display| {
            if gpu {
                enable(state, display, |_, _| panic!("unexpected copy"));
            }
        },
        |_| {},
    );
    match (version, gpu) {
        (3, true) => assert!(
            matches!(
                events.as_slice(),
                [
                    Event::Buffer { .. },
                    Event::LinuxDmabuf {
                        format: XRGB,
                        width: 1280,
                        height: 720
                    },
                    Event::BufferDone
                ]
            ),
            "{events:?}"
        ),
        (3, false) => assert!(
            matches!(events.as_slice(), [Event::Buffer { .. }, Event::BufferDone]),
            "{events:?}"
        ),
        _ => assert!(matches!(events.as_slice(), [Event::Buffer { .. }]), "{events:?}"),
    }
}

#[derive(Debug)]
struct PipeFence {
    read: OwnedFd,
    exportable: bool,
}

impl Fence for PipeFence {
    fn is_signaled(&self) -> bool {
        rustix::io::ioctl_fionread(&self.read).unwrap() > 0
    }

    fn wait(&self) -> Result<(), Interrupted> {
        panic!("blocked the compositor on a fence")
    }

    fn is_exportable(&self) -> bool {
        self.exportable
    }

    fn export(&self) -> Option<OwnedFd> {
        self.exportable.then(|| self.read.try_clone().unwrap())
    }
}

pub(crate) fn check_fenced_copy(exportable: bool) {
    let (read, write) = rustix::pipe::pipe().unwrap();
    let device = Rc::new(core::cell::RefCell::new(()));
    let (events, _) = run_configured(
        false,
        |stream, signal, resume, _| {
            let mut client = Client::connect(stream, 3);
            let frame = client.frame();
            client.roundtrip();
            client.app.events.clear();
            frame.copy(&client.gpu_buffer(1280, XRGB, 42));
            assert!(client.events().is_empty(), "ready before fence");
            signal.send(()).unwrap();
            resume.recv().unwrap();
            for _ in 0..10 {
                let events = client.events();
                if !events.is_empty() {
                    return events;
                }
            }
            panic!("no response after fence")
        },
        |state, display| {
            let source = completed(true);
            let expected = source.buffer.clone().unwrap();
            enable(state, display, move |src, dst| {
                assert_eq!(src, &expected);
                assert_eq!(marker(dst), 42);
                Ok(PipeFence {
                    read: read.try_clone().unwrap(),
                    exportable,
                }
                .into())
            });
            state.complete_capture_frame(source);
            state.output.as_ref().unwrap().change_current_state(
                None,
                Some(Transform::Flipped180),
                None,
                None,
            );
            state.set_capture_source(&device, |(), _, _| panic!("unexpected readback"));
        },
        |_| assert_eq!(rustix::io::write(&write, &[1]).unwrap(), 1),
    );
    assert!(
        matches!(
            events.as_slice(),
            [
                Event::Flags {
                    flags: WEnum::Value(flags)
                },
                Event::Ready { .. }
            ] if *flags == Flags::YInvert
        ),
        "{events:?}"
    );
}

pub(crate) fn check_stuck_fence(exportable: bool) {
    let (read, _write) = rustix::pipe::pipe().unwrap();
    let (events, _) = run_configured(
        false,
        |stream, _, _, _| {
            let mut client = Client::connect(stream, 3);
            let frame = client.frame();
            client.roundtrip();
            client.app.events.clear();
            frame.copy(&client.gpu_buffer(1280, XRGB, 42));
            while client.app.events.is_empty() {
                let _queued = client.queue.blocking_dispatch(&mut client.app).unwrap();
            }
            client.app.events
        },
        |state, display| {
            enable(state, display, move |_, _| {
                Ok(PipeFence {
                    read: read.try_clone().unwrap(),
                    exportable,
                }
                .into())
            });
        },
        |_| {},
    );
    assert!(matches!(events.as_slice(), [Event::Failed]), "{events:?}");
}

fn present_secret(state: &mut Compositor) {
    let now = Rc::new(Cell::new(Instant::now()));
    let clock = now.clone();
    state.set_clock(Rc::new(move || clock.get()));
    show_secret(state);
    let output = state.output.as_ref().unwrap();
    let mut renderer = PixmanRenderer::new().unwrap();
    let mut image: smithay::reexports::pixman::Image<'static, 'static> = renderer
        .create_buffer(Fourcc::Abgr8888, (1280, 720).into())
        .unwrap();
    let mut target = renderer.bind(&mut image).unwrap();
    let mut surface = tehuti::frame::Surface {
        output,
        overlays: &mut tehuti::overlays::Overlays::default(),
        damage: &mut tehuti::frame::Damage::from_output(output),
        age: 0,
    };
    let mut frame = state.frame(&mut renderer, &mut target, &mut surface).unwrap();
    frame.sync.wait().unwrap();
    frame.capture.buffer = completed(true).buffer;
    state.complete_capture_frame(frame.capture);
    now.set(now.get().checked_add(Duration::from_secs(60)).unwrap());
    assert!(state.secret_confirmation_text().is_none(), "prompt still open");
}

pub(crate) fn check_secret() {
    let (events, _) = run_configured(
        false,
        |stream, signal, resume, _| {
            let mut client = Client::connect(stream, 3);
            map_window(&client.globals, &mut client.queue, &mut client.app, &client.shm);
            signal.send(()).unwrap();
            resume.recv().unwrap();
            client.copy_both(false);
            client.events()
        },
        |state, display| enable(state, display, |_, _| panic!("copied a secret")),
        present_secret,
    );
    assert!(
        matches!(events.as_slice(), [Event::Failed, Event::Failed]),
        "{events:?}"
    );
}

pub(crate) fn check_damage(resize: bool) {
    let mut changed = false;
    let (events, _) = run_configured(
        false,
        |stream, signal, resume, _| {
            let mut client = Client::connect(stream, 3);
            client.copy_both(true);
            for _ in 0..2 {
                assert!(client.events().is_empty(), "answered while unchanged");
                signal.send(()).unwrap();
                resume.recv().unwrap();
            }
            client.events()
        },
        |state, display| enable(state, display, |_, _| Ok(SyncPoint::signaled())),
        |state| {
            if changed && resize {
                tehuti::scale::apply(
                    state.output.as_ref().unwrap(),
                    Mode {
                        size: (1024, 768).into(),
                        refresh: 60_000,
                    },
                    1,
                );
                state.fill_output();
            } else {
                state.complete_capture_frame(completed(changed));
            }
            changed = true;
        },
    );
    if resize {
        assert!(
            matches!(events.as_slice(), [Event::Failed, Event::Failed]),
            "{events:?}"
        );
    } else {
        assert_eq!(events.len(), 6);
        for reply in events.chunks(3) {
            assert!(
                matches!(
                    reply,
                    [
                        Event::Flags { .. },
                        Event::Damage {
                            x: 0,
                            y: 0,
                            width: 1280,
                            height: 720
                        },
                        Event::Ready { .. }
                    ]
                ),
                "{events:?}"
            );
        }
    }
}

pub(crate) fn check_recovery() {
    let _results = run_configured(
        false,
        |stream, _, _, _| {
            let mut client = Client::connect(stream, 3);
            for (width, format, tag) in [(1279, XRGB, 1), (1280, ARGB, 2), (1280, XRGB, 3), (1280, XRGB, 4)] {
                let frame = client.frame();
                client.roundtrip();
                client.app.events.clear();
                frame.copy(&client.gpu_buffer(width, format, tag));
                let events = client.events();
                if tag == 4 {
                    assert!(
                        matches!(events.as_slice(), [Event::Flags { .. }, Event::Ready { .. }]),
                        "{events:?}"
                    );
                } else {
                    assert!(matches!(events.as_slice(), [Event::Failed]), "{events:?}");
                }
                frame.destroy();
            }
        },
        |state, display| {
            enable(state, display, |_, buffer| match marker(buffer) {
                3 => Err("cannot bind client buffer".into()),
                4 => Ok(SyncPoint::signaled()),
                _ => panic!("invalid buffer reached renderer"),
            });
        },
        |_| {},
    );
}
