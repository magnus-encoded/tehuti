#[path = "gpu_capture.rs"]
pub mod gpu;

use std::{
    fs::File,
    io::{Read, Seek, Write},
    os::{fd::AsFd, unix::net::UnixStream},
};

use smithay::reexports::wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{Error, Event, Flags, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};
use tehuti::state::Compositor;
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalList, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_output::WlOutput,
        wl_shm::{Format, WlShm},
    },
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
    image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{
        ExtImageCopyCaptureManagerV1, Options,
    },
};

use super::image_capture::{App, map_window, run_clients};

delegate_noop!(App: ZwlrScreencopyManagerV1);

impl Dispatch<ZwlrScreencopyFrameV1, ()> for App {
    fn event(
        app: &mut Self,
        _: &ZwlrScreencopyFrameV1,
        event: Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        app.events.push(event);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Request {
    Exact,
    DuringSecret,
    Narrower,
    Taller,
    WrongFormat,
    Padded,
    Damage,
    DestroyManager,
}

struct Client {
    connection: Connection,
    globals: GlobalList,
    queue: EventQueue<App>,
    app: App,
    output: WlOutput,
    manager: ZwlrScreencopyManagerV1,
    shm: WlShm,
}

impl Client {
    fn connect(stream: UnixStream, version: u32) -> Self {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        Self {
            output: globals.bind(&handle, 1..=4, ()).unwrap(),
            manager: globals.bind(&handle, version..=version, ()).unwrap(),
            shm: globals.bind(&handle, 1..=1, ()).unwrap(),
            connection,
            globals,
            queue,
            app: App::default(),
        }
    }

    fn roundtrip(&mut self) {
        let _sent = self.queue.roundtrip(&mut self.app).unwrap();
    }

    fn frame(&self) -> ZwlrScreencopyFrameV1 {
        self.manager
            .capture_output(0, &self.output, &self.queue.handle(), ())
    }

    fn buffer(&mut self, version: u32, request: Request) -> (File, WlBuffer) {
        self.roundtrip();
        let events = core::mem::take(&mut self.app.events);
        let [
            Event::Buffer {
                format: WEnum::Value(mut format),
                mut width,
                mut height,
                mut stride,
            },
            ref rest @ ..,
        ] = events[..]
        else {
            panic!("expected an shm offer, got {events:?}");
        };
        assert_eq!((width, height, stride), (1280, 720, 5120));
        assert_eq!(format, Format::Argb8888);
        if version >= 3 {
            assert!(
                matches!(
                    rest,
                    [Event::BufferDone] | [Event::LinuxDmabuf { .. }, Event::BufferDone]
                ),
                "{rest:?}"
            );
        } else {
            assert!(rest.is_empty(), "{rest:?}");
        }
        match request {
            Request::Narrower => width = width.saturating_sub(1),
            Request::Taller => height = height.saturating_add(1),
            Request::WrongFormat => format = Format::Xrgb8888,
            Request::Padded => stride = stride.saturating_add(4),
            Request::Exact | Request::DuringSecret | Request::Damage | Request::DestroyManager => {}
        }
        let bytes = stride.checked_mul(height).unwrap();
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&vec![0x55; usize::try_from(bytes).unwrap()])
            .unwrap();
        let handle = self.queue.handle();
        let pool = self
            .shm
            .create_pool(file.as_fd(), i32::try_from(bytes).unwrap(), &handle, ());
        let buffer = pool.create_buffer(
            0,
            i32::try_from(width).unwrap(),
            i32::try_from(height).unwrap(),
            i32::try_from(stride).unwrap(),
            format,
            &handle,
            (),
        );
        pool.destroy();
        (file, buffer)
    }
}

pub(super) fn copy(
    version: u32,
    request: Request,
    between: impl FnOnce(&mut Compositor),
) -> (Vec<Event>, Vec<u8>) {
    run_clients(
        false,
        move |stream, signal, resume, _| {
            let mut client = Client::connect(stream, version);
            if request == Request::DuringSecret {
                map_window(&client.globals, &mut client.queue, &mut client.app, &client.shm);
            }
            let frame = client.frame();
            if request == Request::DestroyManager {
                client.manager.destroy();
            }
            let (mut file, buffer) = client.buffer(version, request);
            if request == Request::Damage {
                frame.copy_with_damage(&buffer);
                client.roundtrip();
                assert!(client.app.events.is_empty(), "answered before the next change");
            }
            signal.send(()).unwrap();
            resume.recv().unwrap();
            if request != Request::Damage {
                frame.copy(&buffer);
            }
            client.roundtrip();
            frame.destroy();
            client.roundtrip();
            file.rewind().unwrap();
            let mut pixels = Vec::new();
            let _length = file.read_to_end(&mut pixels).unwrap();
            (client.app.events, pixels)
        },
        between,
    )
    .0
}

pub(super) fn session_limit() {
    let _results = run_clients(
        true,
        |stream, _, _, barrier| {
            let mut client = Client::connect(stream, 3);
            let handle = client.queue.handle();
            let other: ZwlrScreencopyManagerV1 = client.globals.bind(&handle, 1..=3, ()).unwrap();
            let sources: ExtOutputImageCaptureSourceManagerV1 =
                client.globals.bind(&handle, 1..=1, ()).unwrap();
            let manager: ExtImageCopyCaptureManagerV1 = client.globals.bind(&handle, 1..=1, ()).unwrap();
            let source = sources.create_source(&client.output, &handle, ());
            let _first = client.frame();
            let _second = client.frame();
            let _third = other.capture_output(0, &client.output, &handle, ());
            let fourth = other.capture_output(0, &client.output, &handle, ());
            client.roundtrip();
            assert_eq!(
                client
                    .app
                    .events
                    .iter()
                    .filter(|event| matches!(event, Event::BufferDone))
                    .count(),
                4
            );
            fourth.destroy();
            let _session = manager.create_session(&source, Options::empty(), &handle, ());
            client.roundtrip();
            let _leader = barrier.unwrap().wait();
            let _excess = other.capture_output(0, &client.output, &handle, ());
            assert!(
                client.queue.roundtrip(&mut client.app).is_err(),
                "fifth capture accepted"
            );
            let error = client.connection.protocol_error().unwrap();
            assert_eq!(error.object_interface, "zwlr_screencopy_manager_v1");
        },
        |_| {},
    );
}

#[test]
fn obligation_zwlr_screencopy_manager_v1_capture_output() {
    let (events, _) = copy(1, Request::Exact, |_| {});
    assert!(
        matches!(events.as_slice(), [Event::Flags { flags: WEnum::Value(flags) }, Event::Ready { tv_nsec: 0..=999_999_999, .. }] if *flags == Flags::empty()),
        "{events:?}"
    );
}

#[test]
fn obligation_zwlr_screencopy_manager_v1_capture_output_region() {
    let (events, _) = run_clients(
        false,
        |stream, _, _, _| {
            let mut client = Client::connect(stream, 3);
            let frame = client.manager.capture_output_region(
                0,
                &client.output,
                0,
                0,
                16,
                16,
                &client.queue.handle(),
                (),
            );
            client.roundtrip();
            frame.destroy();
            client.roundtrip();
            client.app.events
        },
        |_| {},
    );
    assert!(matches!(events.as_slice(), [Event::Failed]), "{events:?}");
}

#[test]
fn obligation_zwlr_screencopy_manager_v1_destroy() {
    let (events, _) = copy(3, Request::DestroyManager, |_| {});
    assert!(
        matches!(events.as_slice(), [Event::Flags { .. }, Event::Ready { .. }]),
        "{events:?}"
    );
}

#[test]
fn obligation_zwlr_screencopy_frame_v1_copy() {
    for request in [Request::WrongFormat, Request::Padded] {
        let (events, pixels) = copy(3, request, |_| {});
        assert!(matches!(events.as_slice(), [Event::Failed]), "{events:?}");
        assert!(
            pixels.iter().all(|byte| *byte == 0x55),
            "capture overwrote the buffer"
        );
    }
}

#[test]
fn obligation_zwlr_screencopy_frame_v1_copy_with_damage() {
    let (events, _) = copy(2, Request::Damage, |state| {
        state.complete_capture_frame(tehuti::image_capture::CompletedFrame {
            changed: true,
            ..Default::default()
        });
    });
    assert!(
        matches!(
            events.as_slice(),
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

#[test]
fn obligation_zwlr_screencopy_frame_v1_destroy() {
    let (events, _) = run_clients(
        false,
        |stream, _, _, _| {
            let mut client = Client::connect(stream, 3);
            for _ in 0..5 {
                let frame = client.frame();
                client.roundtrip();
                frame.destroy();
            }
            client.roundtrip();
            client.app.events
        },
        |_| {},
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Event::BufferDone))
            .count(),
        5
    );
}

#[test]
fn pending_frame_fails_when_its_output_disappears() {
    let (events, pixels) = copy(3, Request::Exact, |compositor| {
        compositor.output = None;
        compositor.fill_output();
    });
    assert!(matches!(events.as_slice(), [Event::Failed]), "{events:?}");
    assert!(
        pixels.iter().all(|byte| *byte == 0x55),
        "capture overwrote the buffer"
    );
}

#[test]
fn copying_a_frame_twice_is_a_protocol_error() {
    super::quiet::quietly("screencopy::copying_a_frame_twice_is_a_protocol_error", || {
        let (error, _) = run_clients(
            false,
            |stream, _, _, _| {
                let mut client = Client::connect(stream, 3);
                let frame = client.frame();
                let (_file, buffer) = client.buffer(3, Request::Exact);
                frame.copy(&buffer);
                client.roundtrip();
                frame.copy_with_damage(&buffer);
                assert!(client.queue.roundtrip(&mut client.app).is_err(), "frame reused");
                client.connection.protocol_error().unwrap()
            },
            |_| {},
        );
        assert_eq!(error.object_interface, "zwlr_screencopy_frame_v1");
        assert_eq!(error.code, u32::from(Error::AlreadyUsed));
    });
}
