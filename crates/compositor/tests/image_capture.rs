#![cfg(test)]

#[path = "obligations/quiet.rs"]
pub mod quiet;
#[path = "obligations/screencopy.rs"]
pub mod screencopy;

use screencopy::{Request, copy};
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_frame_v1::{
    Event, Flags,
};

#[test]
fn wlr_screencopy_captures_the_headless_output_into_an_shm_buffer() {
    let (events, pixels) = copy(3, Request::Exact, |_| {});
    assert!(
        matches!(events.as_slice(), [Event::Flags { .. }, Event::Ready { .. }]),
        "{events:?}"
    );
    assert_eq!(pixels.len(), 1280 * 720 * 4);
    assert!(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [30, 20, 10, 255]),
        "expected the headless output in ARGB8888"
    );
}

#[test]
fn wlr_screencopy_signals_y_invert_for_the_nested_output_transform() {
    use smithay::utils::Transform;
    use wayland_client::WEnum;

    let (events, _) = copy(1, Request::Exact, |compositor| {
        let output = compositor.output.as_ref().unwrap();
        output.change_current_state(None, Some(Transform::Flipped180), None, None);
    });
    assert!(
        matches!(
            events.as_slice(),
            [
                Event::Flags {
                    flags: WEnum::Value(Flags::YInvert)
                },
                Event::Ready { .. }
            ]
        ),
        "{events:?}"
    );
}

#[test]
fn wlr_screencopy_fails_without_pixels_while_a_secret_confirmation_is_on_screen() {
    let (events, pixels) = copy(3, Request::DuringSecret, image_capture::show_secret);
    assert!(matches!(events.as_slice(), [Event::Failed]), "{events:?}");
    assert!(
        pixels.iter().all(|byte| *byte == 0x55),
        "capture overwrote the buffer"
    );
}

#[test]
fn wlr_screencopy_rejects_a_buffer_of_another_size() {
    for request in [Request::Narrower, Request::Taller] {
        let (events, pixels) = copy(3, request, |_| {});
        assert!(matches!(events.as_slice(), [Event::Failed]), "{events:?}");
        assert!(
            pixels.iter().all(|byte| *byte == 0x55),
            "capture overwrote the buffer"
        );
    }
}

#[test]
fn wlr_screencopy_frames_count_toward_the_session_limit() {
    quiet::quietly(
        "wlr_screencopy_frames_count_toward_the_session_limit",
        screencopy::session_limit,
    );
}

#[test]
fn screencopy_offers_a_gpu_buffer_only_with_the_gpu_renderer() {
    for version in 1..=3 {
        for gpu in [false, true] {
            screencopy::gpu::check_offer(version, gpu);
        }
    }
}

#[test]
fn screencopy_gpu_copy_uses_the_gpu_source() {
    for exportable in [true, false] {
        screencopy::gpu::check_fenced_copy(exportable);
    }
}

#[test]
fn screencopy_gpu_copy_fails_when_its_fence_is_stuck() {
    for exportable in [true, false] {
        screencopy::gpu::check_stuck_fence(exportable);
    }
}

#[test]
fn screencopy_refuses_a_frame_drawn_with_a_secret() {
    screencopy::gpu::check_secret();
}

#[test]
fn screencopy_with_damage_waits_for_a_change() {
    for resize in [false, true] {
        screencopy::gpu::check_damage(resize);
    }
}

#[test]
fn screencopy_rejects_a_mismatched_gpu_buffer() {
    screencopy::gpu::check_recovery();
}

pub mod image_capture {
    use core::{cell::RefCell, time::Duration};
    use std::{
        io::{Read, Seek, SeekFrom, Write},
        os::{fd::AsFd, unix::net::UnixStream},
        rc::Rc,
        sync::{Arc, Barrier, mpsc},
        thread,
        time::Instant,
    };

    use proptest::prelude::*;
    use smithay::{
        output::Mode,
        reexports::{
            wayland_protocols::ext::image_copy_capture::v1::server::ext_image_copy_capture_frame_v1::FailureReason,
            wayland_server::{Display, protocol::wl_shm::Format as ServerFormat},
        },
    };
    use tehuti::{
        image_capture::{BufferMismatch, FORMATS, encode},
        scale,
        state::{ClientState, Compositor},
    };
    use tehuti_core::secret::DenySecretProvider;
    use tehuti_protocol::SecretReference;
    use wayland_client::{
        Connection, Dispatch, EventQueue, QueueHandle, delegate_noop,
        globals::{GlobalList, GlobalListContents, registry_queue_init},
        protocol::{
            wl_buffer::WlBuffer,
            wl_compositor::WlCompositor,
            wl_output::WlOutput,
            wl_pointer::WlPointer,
            wl_registry::WlRegistry,
            wl_seat::WlSeat,
            wl_shm::{self, WlShm},
            wl_shm_pool::WlShmPool,
            wl_surface::WlSurface,
        },
    };
    use wayland_protocols::ext::{
        image_capture_source::v1::client::{
            ext_image_capture_source_v1::ExtImageCaptureSourceV1,
            ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
        },
        image_copy_capture::v1::client::{
            ext_image_copy_capture_cursor_session_v1::ExtImageCopyCaptureCursorSessionV1,
            ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1},
            ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
            ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
        },
    };
    use wayland_protocols::xdg::shell::client::{
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::XdgToplevel,
        xdg_wm_base::{self, XdgWmBase},
    };

    fn pixel(format: ServerFormat, bytes: [u8; 4]) -> [u8; 4] {
        let [first, second, third, fourth] = bytes;
        if matches!(format, ServerFormat::Argb8888 | ServerFormat::Xrgb8888) {
            [third, second, first, fourth]
        } else {
            bytes
        }
    }

    fn generated_image() -> impl Strategy<Value = image::RgbaImage> {
        (1_u32..12, 1_u32..12).prop_flat_map(|(width, height)| {
            proptest::collection::vec(
                any::<u8>(),
                usize::try_from(width.saturating_mul(height).saturating_mul(4)).unwrap_or(0),
            )
            .prop_map(move |bytes| image::RgbaImage::from_raw(width, height, bytes).unwrap_or_default())
        })
    }

    proptest! {
        #[test]
        fn encoded_buffers_decode_to_the_frame_and_keep_row_padding(
            image in generated_image(),
            format in proptest::sample::select(FORMATS.to_vec()),
            padding in 0_usize..9,
            filler in any::<u8>(),
        ) {
            let (width, height) = image.dimensions();
            let row = usize::try_from(width).unwrap_or(0).saturating_mul(4);
            let stride = row.saturating_add(padding);
            let mut buffer = vec![filler; stride.saturating_mul(usize::try_from(height).unwrap_or(0))];
            prop_assert_eq!(encode(&image, format, (width, height), stride, &mut buffer), Ok(()));
            for (y, line) in buffer.chunks(stride).enumerate() {
                let (pixels, pad) = line.split_at(row);
                prop_assert!(pad.iter().all(|byte| *byte == filler), "row padding was overwritten");
                for (x, bytes) in pixels.as_chunks::<4>().0.iter().enumerate() {
                    let expected = image.get_pixel(u32::try_from(x).unwrap_or(0), u32::try_from(y).unwrap_or(0)).0;
                    prop_assert_eq!(pixel(format, *bytes), expected);
                }
            }
        }

        #[test]
        fn mismatched_buffers_are_refused(image in generated_image(), short in 1_usize..4) {
            let (width, height) = image.dimensions();
            let row = usize::try_from(width).unwrap_or(0).saturating_mul(4);
            let mut buffer = vec![0; row.saturating_mul(usize::try_from(height).unwrap_or(0))];
            prop_assert_eq!(
                encode(&image, ServerFormat::Argb8888, (width.saturating_add(1), height), row, &mut buffer),
                Err(BufferMismatch::Size)
            );
            prop_assert_eq!(
                encode(&image, ServerFormat::Rgb565, (width, height), row, &mut buffer),
                Err(BufferMismatch::Format)
            );
            prop_assert_eq!(
                encode(&image, ServerFormat::Argb8888, (width, height), row.saturating_sub(1), &mut buffer),
                Err(BufferMismatch::Stride)
            );
            let cut = buffer.len().saturating_sub(short);
            prop_assert_eq!(
                encode(&image, ServerFormat::Argb8888, (width, height), row, &mut buffer[..cut]),
                Err(BufferMismatch::Length)
            );
        }
    }

    #[derive(Debug, Default)]
    pub(super) struct App {
        pub(super) events: Vec<super::Event>,
        size: Option<(u32, u32)>,
        formats: Vec<wl_shm::Format>,
        done: bool,
        stopped: bool,
        outcome: Option<Result<(), u32>>,
        configured: bool,
    }

    impl Dispatch<WlRegistry, GlobalListContents> for App {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: <WlRegistry as wayland_client::Proxy>::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for App {
        fn event(
            app: &mut Self,
            _: &ExtImageCopyCaptureSessionV1,
            event: ext_image_copy_capture_session_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use ext_image_copy_capture_session_v1::Event;
            if let Event::BufferSize { width, height } = event {
                app.size = Some((width, height));
            } else if let Event::ShmFormat {
                format: wayland_client::WEnum::Value(format),
            } = event
            {
                app.formats.push(format);
            } else if matches!(event, Event::Done) {
                app.done = true;
            } else if matches!(event, Event::Stopped) {
                app.stopped = true;
            }
        }
    }
    impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for App {
        fn event(
            app: &mut Self,
            _: &ExtImageCopyCaptureFrameV1,
            event: ext_image_copy_capture_frame_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use ext_image_copy_capture_frame_v1::Event;
            if matches!(event, Event::Ready) {
                app.outcome = Some(Ok(()));
            } else if let Event::Failed { reason } = event {
                app.outcome = Some(Err(reason.into()));
            }
        }
    }
    impl Dispatch<XdgWmBase, ()> for App {
        fn event(
            _: &mut Self,
            wm_base: &XdgWmBase,
            event: xdg_wm_base::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping { serial } = event {
                wm_base.pong(serial);
            }
        }
    }
    impl Dispatch<XdgSurface, ()> for App {
        fn event(
            app: &mut Self,
            surface: &XdgSurface,
            event: xdg_surface::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure { serial } = event {
                surface.ack_configure(serial);
                app.configured = true;
            }
        }
    }
    delegate_noop!(App: ignore WlOutput);
    delegate_noop!(App: ignore WlSeat);
    delegate_noop!(App: ignore WlPointer);
    delegate_noop!(App: ExtImageCopyCaptureCursorSessionV1);
    delegate_noop!(App: ignore WlShm);
    delegate_noop!(App: ignore WlShmPool);
    delegate_noop!(App: ignore WlBuffer);
    delegate_noop!(App: ignore WlSurface);
    delegate_noop!(App: ignore WlCompositor);
    delegate_noop!(App: ignore XdgToplevel);
    delegate_noop!(App: ExtOutputImageCaptureSourceManagerV1);
    delegate_noop!(App: ExtImageCaptureSourceV1);
    delegate_noop!(App: ExtImageCopyCaptureManagerV1);

    /// What the client does between announcing the session and capturing.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Plan {
        /// Capture into a buffer this many pixels wider and taller than announced.
        Capture {
            grow: (u32, u32),
        },
        /// Map a window, let the compositor raise a secret confirmation, then capture.
        CaptureDuringSecret,
        /// Let the compositor change the output mode, wait for `stopped`, then capture.
        AwaitStop,
        SourceLimit,
        SessionLimit,
        StoppedSessionLimit,
    }

    /// What a capturing client saw: buffer size, formats, outcome, and the first pixel of its buffer.
    #[derive(Debug)]
    struct Report {
        size: Option<(u32, u32)>,
        formats: Vec<wl_shm::Format>,
        stopped: bool,
        ready: bool,
        failed: Option<u32>,
        first_pixel: [u8; 4],
        limit_refused: bool,
    }

    fn shm_file(bytes: i32) -> std::fs::File {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&vec![0; usize::try_from(bytes).unwrap()]).unwrap();
        file
    }

    pub(super) fn map_window(globals: &GlobalList, queue: &mut EventQueue<App>, app: &mut App, shm: &WlShm) {
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
        let wm_base: XdgWmBase = globals.bind(&handle, 2..=6, ()).unwrap();
        let surface = compositor.create_surface(&handle, ());
        let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
        let toplevel = xdg.get_toplevel(&handle, ());
        toplevel.set_title("Example form".into());
        surface.commit();
        while !app.configured {
            let _dispatched = queue.roundtrip(app).unwrap();
        }
        let file = shm_file(64 * 64 * 4);
        let pool = shm.create_pool(file.as_fd(), 64 * 64 * 4, &handle, ());
        let buffer = pool.create_buffer(0, 64, 64, 64 * 4, wl_shm::Format::Argb8888, &handle, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, 64, 64);
        surface.commit();
        for _ in 0..5 {
            let _dispatched = queue.roundtrip(app).unwrap();
        }
    }

    fn capture(
        queue: &mut EventQueue<App>,
        app: &mut App,
        shm: &WlShm,
        session: &ExtImageCopyCaptureSessionV1,
        grow: (u32, u32),
    ) -> [u8; 4] {
        let handle = queue.handle();
        let (width, height) = app.size.unwrap();
        let (width, height) = (width.saturating_add(grow.0), height.saturating_add(grow.1));
        let stride = i32::try_from(width.saturating_mul(4)).unwrap();
        let bytes = stride.saturating_mul(i32::try_from(height).unwrap());
        let mut file = shm_file(bytes);
        let pool = shm.create_pool(file.as_fd(), bytes, &handle, ());
        let (width, height) = (i32::try_from(width).unwrap(), i32::try_from(height).unwrap());
        let buffer = pool.create_buffer(0, width, height, stride, wl_shm::Format::Argb8888, &handle, ());
        let frame = session.create_frame(&handle, ());
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, width, height);
        frame.capture();
        while app.outcome.is_none() {
            let _dispatched = queue.roundtrip(app).unwrap();
        }
        let mut first_pixel = [0; 4];
        let _start = file.seek(SeekFrom::Start(0)).unwrap();
        file.read_exact(&mut first_pixel).unwrap();
        first_pixel
    }

    fn quota_report(
        globals: &GlobalList,
        queue: &mut EventQueue<App>,
        app: &mut App,
        plan: Plan,
        source: &ExtImageCaptureSourceV1,
        sync: (&mpsc::Sender<()>, &mpsc::Receiver<()>, Option<Arc<Barrier>>),
    ) -> Report {
        let (signal, resume, quota_barrier) = sync;
        let handle = queue.handle();
        let output: WlOutput = globals.bind(&handle, 1..=4, ()).unwrap();
        let sources: ExtOutputImageCaptureSourceManagerV1 = globals.bind(&handle, 1..=1, ()).unwrap();
        let manager: ExtImageCopyCaptureManagerV1 = globals.bind(&handle, 1..=1, ()).unwrap();
        let mut held_sources = Vec::new();
        let mut held_sessions = Vec::new();
        let other_sources: ExtOutputImageCaptureSourceManagerV1 = globals.bind(&handle, 1..=1, ()).unwrap();
        let other_manager: ExtImageCopyCaptureManagerV1 = globals.bind(&handle, 1..=1, ()).unwrap();
        if plan == Plan::SourceLimit {
            for _ in 1..16 {
                held_sources.push(other_sources.create_source(&output, &handle, ()));
            }
            let _dispatched = queue.roundtrip(app).unwrap();
            held_sources.pop().unwrap().destroy();
            held_sources.push(sources.create_source(&output, &handle, ()));
        } else {
            for _ in 1..4 {
                held_sessions.push(other_manager.create_session(source, Options::empty(), &handle, ()));
            }
            let _dispatched = queue.roundtrip(app).unwrap();
            held_sessions.pop().unwrap().destroy();
            held_sessions.push(manager.create_session(source, Options::empty(), &handle, ()));
        }
        let _registered = queue.roundtrip(app).unwrap();
        if plan == Plan::StoppedSessionLimit {
            signal.send(()).unwrap();
            resume.recv().unwrap();
            while !app.stopped {
                let _dispatched = queue.roundtrip(app).unwrap();
            }
        }
        let _cursor = if plan == Plan::SessionLimit {
            held_sessions.pop().unwrap().destroy();
            let seat: WlSeat = globals.bind(&handle, 1..=1, ()).unwrap();
            let pointer = seat.get_pointer(&handle, ());
            let cursor = manager.create_pointer_cursor_session(source, &pointer, &handle, ());
            let _stopped = cursor.get_capture_session(&handle, ());
            let _dispatched = queue.roundtrip(app).unwrap();
            assert!(app.stopped, "cursor capture must stop immediately");
            Some(cursor)
        } else {
            None
        };
        let _leader = quota_barrier.map(|barrier| barrier.wait());
        if plan == Plan::SourceLimit {
            held_sources.push(sources.create_source(&output, &handle, ()));
        } else {
            held_sessions.push(manager.create_session(source, Options::empty(), &handle, ()));
        }
        Report {
            size: app.size,
            formats: app.formats.clone(),
            stopped: app.stopped,
            ready: false,
            failed: None,
            first_pixel: [0; 4],
            limit_refused: queue.roundtrip(app).is_err(),
        }
    }

    fn client(
        stream: UnixStream,
        plan: Plan,
        signal: &mpsc::Sender<()>,
        resume: &mpsc::Receiver<()>,
        quota_barrier: Option<Arc<Barrier>>,
    ) -> Report {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
        let handle = queue.handle();
        let output: WlOutput = globals.bind(&handle, 1..=4, ()).unwrap();
        let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
        let sources: ExtOutputImageCaptureSourceManagerV1 = globals.bind(&handle, 1..=1, ()).unwrap();
        let manager: ExtImageCopyCaptureManagerV1 = globals.bind(&handle, 1..=1, ()).unwrap();
        let mut app = App::default();
        if plan == Plan::CaptureDuringSecret {
            map_window(&globals, &mut queue, &mut app, &shm);
        }
        let source = sources.create_source(&output, &handle, ());
        let session = manager.create_session(&source, Options::empty(), &handle, ());
        while !app.done {
            let _dispatched = queue.roundtrip(&mut app).unwrap();
        }
        if matches!(
            plan,
            Plan::SourceLimit | Plan::SessionLimit | Plan::StoppedSessionLimit
        ) {
            return quota_report(
                &globals,
                &mut queue,
                &mut app,
                plan,
                &source,
                (signal, resume, quota_barrier),
            );
        }
        if !matches!(plan, Plan::Capture { .. }) {
            signal.send(()).unwrap();
            resume.recv().unwrap();
        }
        if plan == Plan::AwaitStop {
            while !app.stopped {
                let _dispatched = queue.roundtrip(&mut app).unwrap();
            }
        }
        let grow = if let Plan::Capture { grow } = plan {
            grow
        } else {
            (0, 0)
        };
        let first_pixel = capture(&mut queue, &mut app, &shm, &session, grow);
        Report {
            size: app.size,
            formats: app.formats,
            stopped: app.stopped,
            ready: app.outcome == Some(Ok(())),
            failed: app.outcome.and_then(Result::err),
            first_pixel,
            limit_refused: false,
        }
    }

    fn run(plan: Plan, between: impl FnOnce(&mut Compositor) + 'static) -> Report {
        let (report, companion) = run_clients(
            matches!(plan, Plan::SourceLimit | Plan::SessionLimit),
            move |stream, signal, resume, barrier| client(stream, plan, signal, resume, barrier),
            between,
        );
        if let Some(companion) = companion {
            assert!(companion.limit_refused);
        }
        report
    }

    pub(super) fn run_clients<T: Send + 'static>(
        pair: bool,
        connect: impl Fn(UnixStream, &mpsc::Sender<()>, &mpsc::Receiver<()>, Option<Arc<Barrier>>) -> T
        + Copy
        + Send
        + 'static,
        between: impl FnOnce(&mut Compositor),
    ) -> (T, Option<T>) {
        let mut between = Some(between);
        run_configured(
            pair,
            connect,
            |_, _| {},
            |compositor| {
                if let Some(action) = between.take() {
                    action(compositor);
                }
            },
        )
    }

    pub(super) fn run_configured<T: Send + 'static>(
        pair: bool,
        connect: impl Fn(UnixStream, &mpsc::Sender<()>, &mpsc::Receiver<()>, Option<Arc<Barrier>>) -> T
        + Copy
        + Send
        + 'static,
        configure: impl FnOnce(&mut Compositor, &Display<Compositor>),
        mut between: impl FnMut(&mut Compositor),
    ) -> (T, Option<T>) {
        let mut display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        let colour = Rc::new(RefCell::new(image::Rgba([10, 20, 30, 255])));
        compositor.set_capture_source(&colour, |colour, _, _| {
            Ok(image::RgbaImage::from_pixel(1280, 720, *colour))
        });
        compositor.set_secret_provider(Box::new(DenySecretProvider));
        let mut event_loop = smithay::reexports::calloop::EventLoop::<Compositor>::try_new().unwrap();
        compositor.watch_capture_fences(&event_loop.handle(), |state| state);
        configure(&mut compositor, &display);
        let (server, stream) = UnixStream::pair().unwrap();
        let _client = display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .unwrap();
        let (signal, signalled) = mpsc::channel();
        let (resume, resumed) = mpsc::channel();
        let quota_barrier = pair.then(|| Arc::new(Barrier::new(2)));
        let companion = quota_barrier.as_ref().map(|barrier| {
            let (peer_server, peer_stream) = UnixStream::pair().unwrap();
            let _peer = display
                .handle()
                .insert_client(peer_server, Arc::new(ClientState::default()))
                .unwrap();
            let barrier = barrier.clone();
            thread::spawn(move || {
                let (mute, _) = mpsc::channel();
                let (_, deaf) = mpsc::channel();
                connect(peer_stream, &mute, &deaf, Some(barrier))
            })
        });
        let thread = thread::spawn(move || connect(stream, &signal, &resumed, quota_barrier));
        let started = Instant::now();
        while !thread.is_finished() || companion.as_ref().is_some_and(|peer| !peer.is_finished()) {
            assert!(started.elapsed() < Duration::from_secs(20), "client timed out");
            let _dispatched = display.dispatch_clients(&mut compositor).unwrap();
            compositor.space.refresh();
            if signalled.try_recv().is_ok() {
                between(&mut compositor);
                resume.send(()).unwrap();
            }
            event_loop.dispatch(Duration::ZERO, &mut compositor).unwrap();
            display.flush_clients().unwrap();
            thread::sleep(Duration::from_millis(1));
        }
        (thread.join().unwrap(), companion.map(|peer| peer.join().unwrap()))
    }

    #[test]
    fn source_limit_spans_manager_bindings_and_destroy_releases_capacity() {
        let report = run(Plan::SourceLimit, |_| {});
        assert!(report.limit_refused, "seventeenth source was accepted");
    }

    #[test]
    fn session_limit_spans_manager_bindings_and_destroy_releases_capacity() {
        let report = run(Plan::SessionLimit, |_| {});
        assert!(report.limit_refused, "fifth session was accepted");
    }

    #[test]
    fn stopped_sessions_keep_their_capacity_until_destroyed() {
        let report = run(Plan::StoppedSessionLimit, |compositor| {
            compositor.output = None;
            compositor.advance_time();
        });
        assert!(report.limit_refused, "stopped sessions escaped the limit");
    }

    #[test]
    fn client_captures_the_headless_output_into_an_shm_buffer() {
        let report = run(Plan::Capture { grow: (0, 0) }, |_| {});
        assert_eq!(report.size, Some((1280, 720)), "buffer size is the output mode");
        assert!(report.formats.contains(&wl_shm::Format::Argb8888), "{report:?}");
        assert!(report.ready, "frame was not ready: {report:?}");
        assert_eq!(report.failed, None, "frame failed");
        assert_eq!(
            report.first_pixel,
            [30, 20, 10, 255],
            "Argb8888 stores blue first"
        );
    }

    /// Format and stride errors never reach the capture: `wl_shm` refuses those buffers first,
    /// and the properties above cover them in `encode`.
    #[test]
    fn a_buffer_of_another_size_fails_with_buffer_constraints() {
        for grow in [(1, 0), (0, 1)] {
            let report = run(Plan::Capture { grow }, |_| {});
            assert!(!report.ready, "mismatched buffer was filled: {report:?}");
            assert_eq!(
                report.failed,
                Some(FailureReason::BufferConstraints.into()),
                "{grow:?}"
            );
            assert_eq!(report.first_pixel, [0; 4], "nothing is written");
        }
    }

    pub(super) fn show_secret(compositor: &mut Compositor) {
        assert!(
            compositor.request_secret_delivery(SecretReference {
                entry: "example".into()
            }),
            "secret request was refused"
        );
        assert!(
            compositor.secret_confirmation_text().is_some(),
            "confirmation not shown"
        );
    }

    #[test]
    fn capture_fails_without_pixels_while_a_secret_confirmation_is_on_screen() {
        let report = run(Plan::CaptureDuringSecret, show_secret);
        assert!(!report.ready, "frame was captured during a secret confirmation");
        assert_eq!(
            report.failed,
            Some(FailureReason::Unknown.into()),
            "refusal hides its reason"
        );
        assert_eq!(report.first_pixel, [0; 4], "nothing is written");
    }

    #[test]
    fn sessions_stop_when_the_output_disappears() {
        let report = run(Plan::AwaitStop, |compositor| {
            compositor.output = None;
            compositor.fill_output();
        });
        assert!(report.stopped);
        assert_eq!(report.failed, Some(FailureReason::Stopped.into()));
        assert_eq!(report.first_pixel, [0; 4]);
    }

    #[test]
    fn sessions_stop_when_the_output_changes_mode() {
        let report = run(Plan::AwaitStop, |compositor| {
            let output = compositor.output.clone().unwrap();
            scale::apply(
                &output,
                Mode {
                    size: (1024, 768).into(),
                    refresh: 60_000,
                },
                1,
            );
            compositor.fill_output();
        });
        assert!(report.stopped, "session was not stopped: {report:?}");
        assert_eq!(
            report.failed,
            Some(FailureReason::Stopped.into()),
            "stale frames fail as stopped"
        );
    }
}
